// **The stubbed event stream never sends a queue older than one the page has read itself**
// (SKEIN-1973).
//
// `streamFromRoutes` (lift.mjs) answers `/api/events` with what the suite's stubbed routes say, read
// through the page. A read takes time, and a suite can change its stub during it: the page's own
// read, sent after the change, then has the new queue and the stream's the old, and the page takes
// a stream's queue as the newest. Two `next-inbox` checks failed on CI that way. This holds one
// stream read open across a stub change, in order, so the race runs the same way every time.
//
// No skein server: the page is one `page.route` answer at a host nothing resolves, and every
// route the stream reads is stubbed here.
//
// What would make this fail: the stream sending what its first read was answered, however many of
// the page's own reads began meanwhile; or asking again forever, rather than leaving out a route
// it cannot read still.
import { chromium } from "playwright";
import { streamFromRoutes } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";

const { check, report } = ledger();
const ORIGIN = "http://stream.test";
const PAGE = `<!doctype html><title>stream</title><script>
window.events = [];
// One stream, read once: the checks are about one answer, not the page's reopening.
const es = new EventSource("/api/events");
for (const kind of ["snapshot", "queue", "gauges"]) es.addEventListener(kind, e => { window.events.push([kind, JSON.parse(e.data)]); if (kind === "gauges") es.close(); });
</script>`;
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

const browser = await chromium.launch();

// A page whose queue stub answers `queue.now`, and whose stream's reads of it can be held: a held
// read is answered what the stub said when it was asked, and sent only once it is released.
async function world() {
  const page = await browser.newPage();
  const queue = { now: ["old"], streamReads: 0, hold: 0, held: [] };
  await page.route(`${ORIGIN}/`, r => r.fulfill({ status: 200, contentType: "text/html", body: PAGE }));
  await page.route("**/api/boxes", r => r.fulfill(json([])));
  await page.route("**/api/fleet/resources", r => r.fulfill(json({ cores: 4 })));
  await page.route("**/api/fleet/claude-limits", r => r.fulfill({ status: 204 }));
  await page.route("**/api/queue", async r => {
    const answer = { waiting: queue.now.map(headline => ({ source: "box", headline })) };
    if (!r.request().headers()["x-skein-stream-read"]) return r.fulfill(json(answer));
    queue.streamReads++;
    if (queue.hold > 0) {
      queue.hold--;
      await new Promise(go => queue.held.push(go));
    }
    await r.fulfill(json(answer));
  });
  await streamFromRoutes(page);
  return { page, queue };
}
// The stream's next read of the queue has its answer and is held.
const heldRead = async (page, queue) => {
  for (const end = Date.now() + 8000; !queue.held.length && Date.now() < end;) await page.waitForTimeout(20);
  if (!queue.held.length) throw new Error(`no stream read of the queue was held (it read ${queue.streamReads} time(s))`);
};
const release = queue => { for (const go of queue.held.splice(0)) go(); };
const ownRead = page => page.evaluate(() => fetch("/api/queue").then(r => r.json()));
// The stream's one answer, once whole: its gauges come last.
const answered = async page => {
  for (const end = Date.now() + 8000; Date.now() < end;) {
    const ev = await page.evaluate(() => window.events);
    if (ev.some(([k]) => k === "gauges")) return ev;
    await page.waitForTimeout(50);
  }
  throw new Error(`the stream sent nothing whole: ${JSON.stringify(await page.evaluate(() => window.events))}`);
};
const queued = ev => ev.filter(([k]) => k === "queue").map(([, d]) => d.waiting.map(w => w.headline));

await check("a stream read nobody overtakes is sent as the stub answered it, read once", async () => {
  const { page, queue } = await world();
  await page.goto(`${ORIGIN}/`);
  const got = queued(await answered(page));
  if (JSON.stringify(got) !== JSON.stringify([["old"]])) throw new Error(`queue events: got ${JSON.stringify(got)}, want [["old"]]`);
  if (queue.streamReads !== 1) throw new Error(`the stream read the queue ${queue.streamReads} times, want 1`);
  await page.close();
});

await check("a slow stream read across a stub change sends the new queue, not the one it was answered first", async () => {
  const { page, queue } = await world();
  queue.hold = 1;
  await page.goto(`${ORIGIN}/`);
  await heldRead(page, queue);      // the stream's read has its answer, ["old"]
  queue.now = ["new"];              // the suite changes its stub
  const own = await ownRead(page);  // and the page reads it, as an act of its own would
  if (own.waiting[0].headline !== "new") throw new Error(`the page's own read: ${JSON.stringify(own)}`);
  release(queue);                   // the old answer reaches the stream after the page's
  const got = queued(await answered(page));
  if (JSON.stringify(got) !== JSON.stringify([["new"]])) throw new Error(`queue events: got ${JSON.stringify(got)}, want [["new"]]`);
  await page.close();
});

await check("a stream read overtaken every time it is asked is left out, and the rest of the stream still answers", async () => {
  const { page, queue } = await world();
  queue.hold = 3;
  await page.goto(`${ORIGIN}/`);
  for (let n = 0; n < 3; n++) {
    await heldRead(page, queue);
    queue.now = [`change ${n}`];
    await ownRead(page);
    release(queue);
  }
  const ev = await answered(page);
  const got = queued(ev);
  if (got.length) throw new Error(`queue events: got ${JSON.stringify(got)}, want none`);
  if (queue.streamReads !== 3) throw new Error(`the stream read the queue ${queue.streamReads} times, want 3`);
  if (!ev.some(([k]) => k === "snapshot")) throw new Error(`the routes nobody overtook were left out too: ${JSON.stringify(ev)}`);
  await page.close();
});

await browser.close();
const failed = report();
process.exit(failed.length ? 1 : 0);
