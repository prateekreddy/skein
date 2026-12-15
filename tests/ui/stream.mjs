// Does the page draw from the event stream itself, and ask for nothing on a timer while it does?
//
// Until SKEIN-1523 the stream was only a trigger: every `snapshot`, `changed` or `behind` made the
// page ask `/api/boxes` and `/api/queue` again, a dropped stream fell back to a fixed four-second
// timer, and the routes the stream did not cover were polled. Now the stream carries the board and
// the Inbox, and names a route whose answer changed (`stale`), so the page asks that one route. So
// what is held here is the page's half (`follow`, `takeBoxes`, `takeQueue` and `NX_STALE` in
// src/web/next/boot.js; `boardAfter` and `streamRetryIn` in cockpit/src/stream.mjs):
//
// - a `snapshot` and a `changed` redraw the board from what they carry, with no fetch and no timer;
// - a `queue` redraws the Inbox from what it carries, and wins over an `/api/queue` read in flight;
// - the Inbox's headline and the tab title are the standing the `queue` carries, never a count of
//   its rows: every box in the fleet is a row, and a quiet one owes nothing (`ibHeadline`,
//   SKEIN-1961); the palette's Inbox says the same (`palCommands`, SKEIN-1943);
// - a `stale` asks the route it names and nothing else; a route the page does not show, nothing;
// - a `gauges` redraws the rail's gauges from what it carries, with no fetch and no timer: the
//   machine's figures and the Claude limits were asked every ten and thirty seconds until then
//   (`takeGauges`, `gaugesFrom`);
// - a `reconcilers` redraws the Fleet page's list of the loops skein runs by itself from what it
//   carries (`takeReconcilers`);
// - a `stale /api/mailbox` reads the mailbox again only while its reader is open, in place of the
//   reader's five-second poll (`NX_STALE`);
// - the heartbeat asks for nothing; `behind` asks everything the stream would have said, the
//   gauges' and the reconcilers' routes among it (`loadMachine`, `loadReconcilers`);
// - a `changed` with no board to apply it to asks for the board;
// - `pty-freed` reopens a terminal refused for the cap (box.js's `termsWaiting`);
// - the Fleet page's paired machines are asked on `stale /api/machine/peers`, and the add dialog's
//   act on `stale /api/acts/<id>`, on `behind` and on a stream opened again, never on a timer
//   (`fsPeersAgain`, repo-add.js's `arActEnded`, `nxStaleWait`; SKEIN-1938);
// - the pip says live on open and reconnecting on an error, and the stream is opened again on a
//   backoff that an open resets;
// - a stream opened again after an error asks each `NX_STALE` route once, since a `stale` sent
//   while it was down is not sent again; the first open does not, nor a retry that failed
//   (`nxStreamLost`, SKEIN-1945).
//
// It runs the page's real functions, lifted out of next.html, against a fake EventSource, a fake
// clock and a `fetch` that records every call, because "the string `queue` appears in next.html"
// would pass on a listener that asks the route again or on one that was commented out.
//
// # How each check is made to fail
//
// Each was planted in src/web/next/boot.js (or cockpit/src/stream.mjs), the page rebuilt, and the
// suite run; the check named went red:
//
// - the `changed` listener put back to `loadBoxes`: "a change is drawn from what it carries".
// - the `queue` listener calling `loadQueue()`: "the Inbox is drawn from the event".
// - the `gauges` listener left out of `follow`, or `takeGauges` keeping the old figures: "the
//   gauges are drawn from the event"; `loadMachine` left out of `behind`: "ticks missed: everything
//   the stream carries or names is asked again".
// - the `reconcilers` listener left out of `follow`: "the loops skein runs are drawn from the
//   event"; `loadReconcilers` left out of `behind`: "ticks missed: …".
// - `flReconcilers` drawing `r.keeps` where `r.said` goes: "the Fleet page lists each loop with how
//   its last pass went, in its own words".
// - the `/api/mailbox` entry gone from `NX_STALE`: "a stale mailbox is read again while its reader
//   is open"; reading whether or not it is open: "… and not while it is closed".
// - `ibHeadline` counting `NX.queue` (or `takeQueue` not keeping the standing): "the headline is
//   calm when the standing is, over a quiet box's row".
// - `palCommands` counting `NX.queue` again: "the palette's Inbox says the standing, not the rows".
// - `boardAfter` not ageing a held row: "a row the change did not carry keeps ageing".
// - `onopen` not resetting `nxFollowTries`: "an open stream starts the backoff over".
// - `onerror` not setting `nxStreamLost`: "a stream opened again asks each route it names once".
// - the routes asked in `onerror` rather than at the open: "a retry that fails asks none of them".
//
//   node tests/ui/stream.mjs
import { grab, harness, nextPage } from "./lift.mjs";
import { boardAfter, gaugesFrom, staleAsks, streamRetryIn } from "../../cockpit/src/stream.mjs";
import { inboxHeadline } from "../../cockpit/src/inbox.mjs";
import { fleetReconcilers } from "../../cockpit/src/fleet.mjs";

const t = harness();

// The page's world, stubbed down to what `follow` and the two `take`s touch.
function page() {
  const streams = [];
  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
      streams.push(this);
    }
    addEventListener(name, fn) { (this.listeners[name] ||= []).push(fn); }
    close() { this.closed = true; }
    // A closed stream hears nothing: what the server sends meanwhile is lost to it.
    fire(name, data) { if (this.closed) return; for (const fn of this.listeners[name] || []) fn({ data: data === undefined ? "" : JSON.stringify(data) }); }
  }
  const el = { live: { on: false, classList: null }, livetext: { textContent: "" }, inboxsub: { textContent: "" } };
  const doc = { title: "", getElementById: id => el[id] };
  el.live.classList = { add: c => { if (c === "on") el.live.on = true; }, remove: c => { if (c === "on") el.live.on = false; } };
  const timers = [];
  const clock = { now: 1_000_000 };
  const asked = { fetches: [], boxes: 0, queue: 0, jobs: 0, update: 0, peers: 0, machine: 0, reconcilers: 0, fleet: 0, mailbox: 0, drawn: 0, gauges: 0, waiting: [], acts: [] };
  // The add dialog's act, as `GET /api/acts/<id>` answers it: running until a test ends it.
  const act = { state: "running" };
  const NX = { boxes: [], boxesAt: 0, queue: [], standing: null, queueAt: 0, tabs: [], res: null, limits: null, reconcilers: null };
  const MB = { open: false };
  const body = `
    let NX_KNOWN_BOXES = null;
    let NX_LISTED = null;
    let nxQueueSent = 0, nxQueueDrawn = 0;
    let nxFollowTries = 0;
    ${grab("nxStreamLost", nextPage)}
    ${grab("takeBoxes", nextPage)}
    ${grab("takeQueue", nextPage)}
    ${grab("NX_STALE", nextPage)}
    ${grab("NX_WAITS", nextPage)}
    ${grab("nxStaleWait", nextPage)}
    ${grab("nxEveryWait", nextPage)}
    ${grab("arActEnded", nextPage)}
    ${grab("takeGauges", nextPage)}
    ${grab("takeReconcilers", nextPage)}
    ${grab("follow", nextPage)}
    ${grab("ibHeadline", nextPage)}
    follow();
    return { get listed() { return NX_LISTED; }, get tries() { return nxFollowTries; }, arActEnded, waits: NX_WAITS, ibHeadline };
  `;
  const stubs = {
    EventSource: FakeEventSource,
    document: doc,
    inboxHeadline,
    setTimeout: (fn, ms) => { timers.push({ fn, ms, done: false }); return timers.length; },
    setInterval: (fn, ms) => { timers.push({ fn, ms, done: false, every: true }); return timers.length; },
    clearTimeout: id => { if (timers[id - 1]) timers[id - 1].done = true; },
    fetch: url => { asked.fetches.push(url); return new Promise(() => {}); },
    Date: { now: () => clock.now },
    NX,
    boardAfter,
    gaugesFrom,
    streamRetryIn,
    renderGauges: () => { asked.gauges++; },
    renderRail: () => {},
    renderFleet: () => { asked.fleet++; },
    loadMachine: () => { asked.machine++; },
    loadReconcilers: () => { asked.reconcilers++; },
    MB,
    loadMailboxReader: () => { asked.mailbox++; },
    loadBoxes: () => { asked.boxes++; },
    loadQueue: () => { asked.queue++; },
    loadJobs: () => { asked.jobs++; },
    updShown: () => true,
    loadUpdate: () => { asked.update++; },
    fsPeersAgain: () => { asked.peers++; },
    staleAsks,
    AR: { open: true },
    arJson: async url => { asked.acts.push(url); return { status: 200, v: { ...act } }; },
    personsBoxes: list => list.filter(b => !b.visiting),
    goneTabs: () => [],
    closeBox: () => {},
    renderAll: () => { asked.drawn++; },
    frAfterBoxes: () => {},
    termsWaiting: why => { asked.waiting.push(why); },
    boxWireOnBoard: () => {},
    repoMoveWaitTick: () => {},
  };
  const state = new Function(...Object.keys(stubs), body)(...Object.values(stubs));
  // Run every timer due within `ms`, as a clock moving on would.
  const tick = ms => {
    clock.now += ms;
    for (const x of timers.splice(0)) {
      if (!x.done && x.ms <= ms) x.fn(); else if (!x.done) timers.push({ ...x, ms: x.ms - ms });
    }
  };
  return { streams, el, doc, asked, act, NX, MB, clock, timers, state, tick, last: () => streams[streams.length - 1] };
}

const box = (name, state, age) => ({ name, state, age_secs: age });

const p = page();
t.check("the page opens the event stream", p.last().url, "/api/events");

p.last().fire("snapshot", { event: "snapshot", boxes: [box("a", "live", 5), box("b", "live", 50), { ...box("v", "live", 1), visiting: true }] });
t.check("a snapshot is drawn from what it carries", [p.NX.boxes.map(b => b.name), p.asked.drawn], [["a", "b"], 1]);
t.check("and the board's age is stamped with when it arrived", p.NX.boxesAt, p.clock.now);

p.clock.now += 10_000;
p.last().fire("changed", { event: "changed", boxes: [box("a", "waiting", 0), box("c", "live", 2)], gone: ["v"] });
t.check("a change is drawn from what it carries",
  [p.NX.boxes.map(b => `${b.name}:${b.state}`), p.asked.drawn], [["a:waiting", "b:live", "c:live"], 2]);
t.check("a row the change did not carry keeps ageing", p.NX.boxes.find(b => b.name === "b").age_secs, 60);
t.check("and a box that went is gone from the whole list too", p.state.listed.map(b => b.name), ["a", "b", "c"]);

// `queue::Row`s as the server sends them: a box that needs you, and one that is over.
const asking = { source: "box", need: "you", name: "a", state: "needs-input" };
const over = { source: "box", need: "quiet", name: "q", state: "ended" };
const inbox = { event: "queue", standing: { standing: "needs-you", rows: 1 }, waiting: [asking, over] };
p.last().fire("queue", inbox);
t.check("the Inbox is drawn from the event", [p.NX.queue, p.asked.drawn], [inbox.waiting, 3]);
p.state.ibHeadline();
t.check("the headline and the tab title are the standing it carries", [p.el.inboxsub.textContent, p.doc.title], ["1 needs you", "(1) skein"]);
// The box answered: the server says calm, and its row is still sent, as every box's is.
p.last().fire("queue", { event: "queue", standing: { standing: "calm" }, waiting: [over] });
p.state.ibHeadline();
t.check("the headline is calm when the standing is, over a quiet box's row", [p.el.inboxsub.textContent, p.doc.title], ["nothing waiting", "skein"]);
p.last().fire("queue", inbox);
p.state.ibHeadline();
// The palette's Inbox line, over the same queue: a box that ended its turn and a working one are
// rows too, and the server's standing is calm.
const palInbox = NX => new Function("palMode", "NX", "SETTING_PAGES", "labelOf", "railDot", "groupOf",
  "memoryCommands", "mailboxCommands", "inboxHeadline", `${grab("palCommands", nextPage)}\nreturn palCommands();`)(
  "", NX, [], s => s, () => "", () => "", () => [], () => [], inboxHeadline).find(c => c.label === "Inbox").meta;
const turnEnded = { source: "box", need: "your-attention", name: "t", state: "waiting" };
const working = { source: "box", need: "machine", name: "w", state: "working" };
t.check("the palette's Inbox says the standing, not the rows",
  [palInbox({ boxes: [], repos: [], queue: [turnEnded, working, over], standing: { standing: "calm" } }),
    palInbox({ boxes: [], repos: [], queue: [asking, turnEnded, working], standing: { standing: "needs-you", rows: 1 } })],
  ["nothing waiting", "1 needs you"]);

const resources = { cpus: 8, cpu_busy: 2.5, mem_total: 16384, mem_used: 4096 };
const limits = { read_at: 7, from_box: "a", five_hour: { used_percentage: 42, resets_at: 9 }, seven_day: null };
p.last().fire("gauges", { event: "gauges", resources, limits });
t.check("the gauges are drawn from the event", [p.NX.res, p.NX.limits, p.asked.gauges], [resources, limits, 1]);
p.last().fire("gauges", { event: "gauges", resources: null, limits });
t.check("and a sandbox that stopped answering is drawn as no reading", [p.NX.res, p.asked.gauges], [null, 2]);

const loops = [{ name: "logins", keeps: "a login everywhere", last: "ok", last_ended: "2026-12-15T12:00:00Z" }];
const fleetDrawn = p.asked.fleet;
p.last().fire("reconcilers", { event: "reconcilers", reconcilers: loops });
t.check("the loops skein runs are drawn from the event", [p.NX.reconcilers, p.asked.fleet - fleetDrawn, p.asked.reconcilers], [loops, 1, 0]);

// What the Fleet page draws of them, under the heavy jobs: one line each, its name, what it keeps,
// how its last pass went and when. Fails on: the list not drawn, a failure without its own words.
const drawLoops = reconcilers => new Function("NX", "fleetReconcilers", `${grab("esc", nextPage)}\n${grab("flReconcilers", nextPage)}\nreturn flReconcilers();`)(
  { reconcilers }, (list, now) => fleetReconcilers(list, now));
const loopsHtml = drawLoops([...loops, { name: "pairs", keeps: "granted", last: "failed", failures: 2, error: "no <token>", last_ended: "2026-12-15T12:00:00Z" }]);
t.check("the Fleet page lists each loop with how its last pass went, in its own words",
  [(loopsHtml.match(/data-reconciler=/g) || []).length, loopsHtml.includes("a login everywhere"),
    loopsHtml.includes("failed (2 times in a row): no &lt;token&gt;"), loopsHtml.includes("last ran")],
  [2, true, true, true]);
t.check("and nothing at all while there are none", drawLoops(null), "");

p.MB.open = true;
p.last().fire("stale", { event: "stale", route: "/api/mailbox" });
t.check("a stale mailbox is read again while its reader is open", p.asked.mailbox, 1);
p.MB.open = false;
p.last().fire("stale", { event: "stale", route: "/api/mailbox" });
t.check("… and not while it is closed", p.asked.mailbox, 1);

const drawn = p.asked.drawn;
for (let i = 0; i < 6; i++) p.last().fire("alive");
t.check("the heartbeat asks for nothing", p.asked.drawn, drawn);

p.last().fire("stale", { event: "stale", route: "/api/fleet/jobs" });
p.last().fire("stale", { event: "stale", route: "/api/update" });
p.last().fire("stale", { event: "stale", route: "/api/nothing-shown" });
t.check("a stale route is asked again, and only the routes the page shows", [p.asked.jobs, p.asked.update], [1, 1]);

// The point of the change: with all of that, the page fetched nothing and set no timer.
t.check("no route was asked for the board, the Inbox, the gauges or the loops", [p.asked.boxes, p.asked.queue, p.asked.machine, p.asked.reconcilers, p.asked.fetches], [0, 0, 0, 0, []]);
p.tick(60_000);
t.check("and nothing is asked on a timer", [p.asked.boxes, p.asked.queue, p.asked.machine, p.asked.reconcilers, p.asked.mailbox, p.asked.jobs, p.asked.update, p.timers.length], [0, 0, 0, 0, 1, 1, 1, 0]);

p.last().fire("behind");
t.check("ticks missed: everything the stream carries or names is asked again",
  [p.asked.boxes, p.asked.queue, p.asked.machine, p.asked.reconcilers, p.asked.jobs, p.asked.update], [1, 1, 1, 1, 2, 2]);

// A drawn board also reopens terminals waiting for their box (`wait-box`); this is the other one.
p.asked.waiting.length = 0;
p.last().fire("pty-freed");
t.check("a freed terminal slot reopens the terminals waiting for one", p.asked.waiting, ["wait-pty"]);

const fresh = page();
fresh.last().fire("changed", { event: "changed", boxes: [box("a", "live", 1)], gone: [] });
t.check("a change with no board to apply it to asks for the board", [fresh.asked.boxes, fresh.asked.drawn], [1, 0]);

const q = page();
q.last().onopen();
t.check("the pip says live once the stream is open", [q.el.live.on, q.el.livetext.textContent], [true, "live"]);
q.last().onerror();
t.check("an error says reconnecting", [q.el.live.on, q.el.livetext.textContent], [false, "reconnecting"]);
t.check("closes the stream that failed", q.streams[0].closed, true);
t.check("and opens it again after a second, without asking any route meanwhile",
  [q.timers.map(x => x.ms), q.asked.boxes, q.asked.queue], [[1000], 0, 0]);
q.tick(1000);
t.check("the stream is opened again", q.streams.length, 2);
q.last().onerror();
q.tick(1000);
t.check("a second failure in a row waits longer", [q.streams.length, q.timers.map(x => x.ms)], [2, [1000]]);
q.tick(1000);
q.last().onopen();
t.check("an open stream starts the backoff over", q.state.tries, 0);

// A `stale` sent while the stream was down is not sent again (SKEIN-1945): the open after an error
// asks each route the stream names once, however many retries failed before it.
const down = page();
down.last().onopen();
t.check("the first open asks none of the routes the stream names, the page reads them anyway",
  [down.asked.jobs, down.asked.update, down.asked.peers], [0, 0, 0]);
down.last().onerror();
// Sent while the stream was down: the page never hears it.
down.last().fire("stale", { event: "stale", route: "/api/fleet/jobs" });
down.tick(1000);
down.last().onerror();
down.tick(2000);
t.check("a retry that fails asks none of them", [down.streams.length, down.asked.jobs, down.asked.update, down.asked.peers], [3, 0, 0, 0]);
down.last().onopen();
t.check("a stream opened again asks each route it names once",
  [down.asked.jobs, down.asked.update, down.asked.peers], [1, 1, 1]);
t.check("and not the board or the Inbox, which the new stream carries", [down.asked.boxes, down.asked.queue], [0, 0]);
down.tick(60_000);
t.check("nor again on a timer", [down.asked.jobs, down.asked.update, down.asked.peers, down.timers.length], [1, 1, 1, 0]);
down.last().onerror();
down.tick(1000);
down.last().onopen();
t.check("a second drop asks them once more", [down.asked.jobs, down.asked.update, down.asked.peers], [2, 2, 2]);

// The polls the dialogs kept until SKEIN-1938, each now a `stale` the server sends where the
// answer is written: a paired machine looked at, and a box create's act ended.
const fs = page();
fs.last().fire("stale", { event: "stale", route: "/api/machine/peers" });
t.check("the paired machines are asked again when the stream names them", fs.asked.peers, 1);
fs.tick(60_000);
t.check("and not on a timer", [fs.asked.peers, fs.timers.length], [1, 0]);

const settle = () => new Promise(res => setImmediate(res));
const ar = page();
let ended = null;
ar.state.arActEnded("create-web-x").then(look => { ended = look; });
await settle();
t.check("the add dialog asks the create's act once", ar.asked.acts, ["/api/acts/create-web-x"]);
ar.tick(60_000);
await settle();
t.check("and not again on a timer while it runs", [ar.asked.acts.length, ar.timers.length, ended], [1, 0, null]);
ar.last().fire("stale", { event: "stale", route: "/api/acts/create-web-other" });
ar.last().fire("stale", { event: "stale", route: "/api/fleet/jobs" });
await settle();
t.check("another act, or another route, named stale is not its act", ar.asked.acts.length, 1);
ar.last().fire("stale", { event: "stale", route: "/api/acts/create-web-x" });
await settle();
t.check("its act named stale is asked again", ar.asked.acts.length, 2);
ar.last().fire("behind");
await settle();
t.check("ticks missed ask it again too", ar.asked.acts.length, 3);
// The stream drops and opens again: an end sent while it was down is not sent again.
ar.last().onerror();
ar.tick(1000);
ar.act.state = "ended"; ar.act.code = 0;
ar.last().onopen();
await settle();
t.check("a stream opened again asks it again, and the end it finds is the answer",
  [ar.asked.acts.length, ended && ended.code], [4, 0]);
t.check("and nothing is left waiting", ar.state.waits.size, 0);

t.done();
