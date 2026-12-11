// Can the page tell a calm fleet from a dead server, and does a calm fleet cost it nothing?
//
// On the current cockpit it could not: the staleness banner aged the last box data, the stream
// deliberately sends none while nothing moves, so every quiet afternoon put up "board is Ns stale —
// reconnecting…" on a fleet where everything was fine. The producer now sends an `alive` event
// every ten seconds (`stream::ALIVE_EVERY`), which Rust proves is SENT, so the connection under a
// quiet fleet never goes ten minutes carrying zero bytes.
//
// /next (`follow`, src/web/next/boot.js) has no banner to age: the stream is the trigger and the
// routes are the data. Its pip says "live" from the stream's own open and "reconnecting" from its
// error, which a quiet fleet never raises. So what is held here is the page's half of that:
//
// - a data event (`snapshot`, `changed`, `behind`) asks the routes again — once for a burst;
// - the heartbeat asks nothing, so the ten-second beat costs the page no fetch;
// - the pip is live once open, says reconnecting on an error, and the stream is opened again;
// - `pty-freed` reopens a terminal refused for the cap (box.js's `termsWaiting`).
//
// It runs the page's real `follow` and `askSoon`, lifted out of next.html, against a fake
// EventSource and a fake clock, because "the string `changed` appears in next.html" would pass on a
// listener that asks for the wrong thing or on one that was commented out.
//
// # How each check is made to fail
//
// Each was planted in src/web/next/boot.js, the page rebuilt, and the suite run; the check named
// went red:
//
// - `changed` left out of the listened names: "a change asks the fleet and the queue again", and
//   the two checks after it, which count on from it.
// - `askSoon` calling the routes at once instead of after its timer: "a burst of events is asked
//   about once", and the heartbeat's check, which counts on from it.
// - `alive` added to the listened names: "the heartbeat asks for nothing".
// - `onerror` not scheduling `follow` again: "and the stream is opened again".
//
//   node tests/ui/stream.mjs
import { grab, harness, nextPage } from "./lift.mjs";

const t = harness();

// The page's world, stubbed down to what `follow` touches.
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
    fire(name) { for (const fn of this.listeners[name] || []) fn({ data: "" }); }
  }
  const el = { live: { on: false, classList: null }, livetext: { textContent: "" } };
  el.live.classList = { add: c => { if (c === "on") el.live.on = true; }, remove: c => { if (c === "on") el.live.on = false; } };
  const timers = [];
  const asked = { boxes: 0, queue: 0, waiting: [] };
  const body = `
    let nxAskTimer = 0;
    ${grab("askSoon", nextPage)}
    ${grab("follow", nextPage)}
    follow();
  `;
  new Function("EventSource", "document", "setTimeout", "clearTimeout", "loadBoxes", "loadQueue", "termsWaiting", body)(
    FakeEventSource,
    { getElementById: id => el[id] },
    (fn, ms) => { timers.push({ fn, ms, done: false }); return timers.length; },
    id => { if (timers[id - 1]) timers[id - 1].done = true; },
    () => { asked.boxes++; },
    () => { asked.queue++; },
    why => { asked.waiting.push(why); },
  );
  // Run every timer due within `ms`, as a clock moving on would.
  const tick = ms => {
    for (const x of timers.splice(0)) {
      if (!x.done && x.ms <= ms) x.fn(); else if (!x.done) timers.push({ ...x, ms: x.ms - ms });
    }
  };
  return { streams, el, asked, tick, last: () => streams[streams.length - 1] };
}

const p = page();
t.check("the page opens the event stream", p.last().url, "/api/events");

p.last().fire("changed");
p.tick(250);
t.check("a change asks the fleet and the queue again", [p.asked.boxes, p.asked.queue], [1, 1]);

for (const name of ["snapshot", "changed", "behind", "changed"]) p.last().fire(name);
p.tick(250);
t.check("a burst of events is asked about once", [p.asked.boxes, p.asked.queue], [2, 2]);

// The heartbeat's whole job is to keep bytes on the connection. A page that refetched on it would
// ask the server for every box and the queue every ten seconds on a fleet where nothing moved.
for (let i = 0; i < 6; i++) p.last().fire("alive");
p.tick(250);
t.check("the heartbeat asks for nothing", [p.asked.boxes, p.asked.queue], [2, 2]);

p.last().fire("pty-freed");
t.check("a freed terminal slot reopens the terminals waiting for one", p.asked.waiting, ["wait-pty"]);

const q = page();
q.last().onopen();
t.check("the pip says live once the stream is open", [q.el.live.on, q.el.livetext.textContent], [true, "live"]);
q.last().onerror();
t.check("an error says reconnecting", [q.el.live.on, q.el.livetext.textContent], [false, "reconnecting"]);
t.check("closes the stream that failed", q.streams[0].closed, true);
q.tick(4000);
t.check("and the stream is opened again", q.streams.length, 2);
t.check("having asked the routes meanwhile, so the rail does not freeze", [q.asked.boxes, q.asked.queue], [1, 1]);

t.done();
