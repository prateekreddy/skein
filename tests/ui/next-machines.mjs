// Settings → Other machines at /next (SKEIN-2087), in a real browser against two real
// `skein-server`s, each with a skein of its own: the switch turned on at one, its line pasted at the
// other, both listing each other, and the switch turned off. The two answer on loopback ports of
// this computer (`$SKEIN_MACHINE_ADDR`), which stands for the network between two machines.
//
// Faked in the BROWSER, and said at each: what the switch answers in a fleet whose computer has
// several addresses, or needs a command run on it; a pairing written to disk with nothing at its
// address, for Forget; and the status of a machine this suite does not run.
//
// # What makes each check fail
//
// - the switch's answer not drawn, or a line made without being asked for one: "turning it on opens
//   the port and shows a line".
// - `fsPair` sending the field as an address: "the line pasted on the other machine pairs the two".
// - `peerWays` with its two directions swapped, or the look after a pairing not made: "each says
//   which way works, and turning the other's switch on makes it both".
// - `omTurn` not drawing `stops`, or a line left on the page after the switch goes off: "turning it
//   off says what stops, and the next line is refused".
//
// Paired machines, Add a machine and Forget (SKEIN-1740, SKEIN-1767):
//
// - Forget's click calling `fsForget` at once instead of asking: "Forget asks in the page, with what
//   it costs and what the other machine keeps, and Keep it leaves the pairing".
// - `fsForget` not reading the peers again: "Forget removes the record here,
//   and says the other machine could not be told".
// - `fsForget` sending POST instead of DELETE: the same check, as "Not forgotten: Method Not
//   Allowed".
// - `fsPair` not reading the peers again after a join: "a pairing that takes is said, and the
//   machine is listed from the real peers answer".
// What removes the record on disk is held by `tests/server/pair.rs` and
// `machine::pair`'s own test, each broken in turn there.
//
// A peer's status and a machine that forgot this one (SKEIN-1741, SKEIN-1777):
//
// - the status line left out of `fsPeerHtml`: "a pairing that takes is said, and the machine is
//   listed from the real peers answer" and "a paired machine's line carries its status".
// - `fsForget` saying a fixed sentence instead of `fleetForgetDone`'s: "Forget removes the record
//   and the secret file here, and says the other machine could not be told".
// - Dismiss's click not calling `fsForget`: "... and a machine that forgot this one is said and
//   dismissed", as "the note is still drawn after Dismiss".
//
//   node tests/ui/next-machines.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
const { check, report } = ledger();
const browser = await chromium.launch();

// One machine: a skein with its own home and server, and a page open on it.
async function machine(name) {
  const root = freshFixture(fixtureRoot(), "skein-next-machines-ui");
  const home = path.join(root, "home"), fleet = path.join(root, "fleet");
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.mkdirSync(fleet, { recursive: true });
  // What is around the fleet: nothing any place skein knows would show.
  const around = path.join(root, "around");
  fs.mkdirSync(around);
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ github_app_id: "123" }));
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  const door = await openDoor();
  const { log } = await startServer({
    door, token: API_TOKEN,
    env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_MACHINE_ADDR: "127.0.0.1:0", SKEIN_LXC_PROBE_ROOT: around },
  });
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  page.setDefaultTimeout(6000);
  page.seen = erring(page, { say: (kind, what) => `${name}: ${kind}: ${what}` });
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  const m = { root, home, page, log, text: sel => page.locator(sel).innerText() };
  m.open = async () => {
    await page.locator("#nav-settings").click();
    await page.locator('.setnav [data-setting="cost"]').click();
    await page.locator('.setnav [data-setting="machines"]').click();
    if (!(await until(async () => (await page.locator("#omswitch").count()) === 1))) throw new Error(`the page never drew: ${await m.text("#othermachines")}`);
  };
  return m;
}
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f().catch(() => false)) return true; await new Promise(r => setTimeout(r, 80)); }
  return !!(await f());
};
const want = (got, w, what) => { if (!got.includes(w)) throw new Error(`${what} has no ${JSON.stringify(w)}: ${JSON.stringify(got)}`); };
const soon = async (m, sel, w) => {
  if (!(await until(async () => (await m.text(sel)).includes(w)))) throw new Error(`${sel} reads ${JSON.stringify(await m.text(sel).catch(e => e.message))}, not ${JSON.stringify(w)}`);
};
const answers = at => new Promise(res => {
  const [host, port] = [at.slice(0, at.lastIndexOf(":")), Number(at.slice(at.lastIndexOf(":") + 1))];
  const s = net.connect(port, host, () => { s.destroy(); res(true); });
  s.on("error", () => res(false));
});

const a = await machine("a");
const b = await machine("b");
const { page, home, text } = a;
const stored = () => JSON.parse(fs.readFileSync(path.join(home, "config.json"), "utf8"));
const saves = [];
page.on("request", r => { if (r.method() === "POST" && r.url().endsWith("/api/settings")) saves.push(JSON.parse(r.postData())); });

console.log("\nSettings → Other machines");
let first = "";
await check("it is off on a fresh install, with no line and nothing to press but the switch", async () => {
  await a.open();
  if ((await page.locator("#omswitch").getAttribute("aria-checked")) !== "false") throw new Error("the switch reads on");
  want(await text("#omsaid"), "Off: the port is closed", "the switch");
  if (await page.locator("#omnew").count()) throw new Error("a line is offered while it is off");
  want(await text("#fspeers"), "None yet.", "Paired machines");
});
// SKEIN-2149. What would make it fail: the browser's own words for a request nothing answered.
await check("turning it on while nothing answers says the host is not answering", async () => {
  await page.route("**/api/machine/let-in", r => r.abort());
  await page.locator("#omswitch").click();
  if (!(await until(async () => (await text("#othermachines")).includes("Not changed: the host is not answering")))) throw new Error(`it says ${await text("#othermachines")}`);
  await page.unroute("**/api/machine/let-in");
});
await check("turning it on opens the port and shows a line", async () => {
  await page.locator("#omswitch").click();
  if (!(await until(async () => (await page.locator('[data-omtext="line"]').count()) === 1))) throw new Error(`no line: ${await text("#othermachines")}`);
  first = await text('[data-omtext="line"]');
  if (!/^skein-pair:\/\/127\.0\.0\.1:\d+\/[0-9A-Z]{4}(-[0-9A-Z]{4}){4}$/.test(first)) throw new Error(`the line reads ${JSON.stringify(first)}`);
  want(await text("#omlinesaid"), "Works once, until ", "what is said of it");
  if (!(await answers(first.slice(13).split("/")[0]))) throw new Error("nothing answers at the address in the line");
  if (!fs.existsSync(path.join(home, "private/machine/let-in"))) throw new Error("the switch is not on disk, so a restart would lose it");
});
await check("something that is not a line is refused with where to find one, and stays in the field", async () => {
  await b.open();
  await b.page.locator("#omjoinline").fill("192.168.1.20");
  await b.page.locator("#omjoingo").click();
  await soon(b, "#fspairsaid", "That is not a line from another skein. On the other machine, open Settings, Other machines");
  if ((await b.page.locator("#omjoinline").inputValue()) !== "192.168.1.20") throw new Error("what was typed is gone");
});
await check("the line pasted on the other machine pairs the two, and each lists the other", async () => {
  await b.page.locator("#omjoinline").fill(` ${first} `);
  await b.page.locator("#omjoinline").press("Enter");
  await soon(b, "#fspairsaid", "Paired with ");
  if (await b.page.locator("#omjoinline").inputValue()) throw new Error("the used line is still in the field");
  if (!(await until(async () => (await b.page.locator("[data-peer]").count()) === 1))) throw new Error("b does not list a");
  if (!(await until(async () => (await page.locator("[data-peer]").count()) === 1))) throw new Error("a does not list b");
  await soon(a, "#omoffersaid", "Paired with ");
  if (await page.locator('[data-omtext="line"]').count()) throw new Error("the used line is still offered");
});
await check("a line that was used pairs nobody else", async () => {
  await b.page.locator("#omjoinline").fill(first);
  await b.page.locator("#omjoingo").click();
  await soon(b, "#fspairsaid", "Not paired: ");
  if ((await b.page.locator("#omjoinline").inputValue()) !== first) throw new Error("a line that did not pair was taken from the field");
});
await check("each says which way works, and turning the other's switch on makes it both", async () => {
  await soon(b, "[data-peerways]", "One way works: this machine reaches ");
  want(await b.text("[data-peerways]"), 'turn on "Let my other machines reach this skein" above', "b's fix");
  await soon(a, "[data-peerways]", "One way works: ");
  want(await text("[data-peerways]"), " reaches this machine.", "which way at a");
  want(await text("[data-peerways]"), 'For the other way, turn on "Let my other machines reach this skein" on ', "a's fix");
  await b.page.locator("#omswitch").click();
  // Within one look of each machine at the other.
  if (!(await until(async () => (await text("[data-peerways]")).includes("Each reaches the other.") && (await b.text("[data-peerways]")).includes("Each reaches the other."), 30000))) {
    throw new Error(`a: ${await text("[data-peerways]")} b: ${await b.text("[data-peerways]")}`);
  }
});
await check("turning it off says what stops, and the next line is refused", async () => {
  await page.locator("#omnew").click();
  if (!(await until(async () => (await page.locator('[data-omtext="line"]').count()) === 1))) throw new Error("no second line");
  const second = await text('[data-omtext="line"]');
  await page.locator("#omswitch").click();
  await soon(a, "#omstops", "The port is closed. No other machine reaches this skein");
  want(await text("#omstops"), "can no longer send jobs or repos here.", "what stops");
  if (await page.locator('[data-omtext="line"]').count()) throw new Error("the line is still offered");
  if (await answers(second.slice(13).split("/")[0])) throw new Error("the port still answers");
  await b.page.locator("#omjoinline").fill(second);
  await b.page.locator("#omjoingo").click();
  await soon(b, "#fspairsaid", "Not paired: nothing answered at ");
});
await check("a computer with several addresses lets the person pick, and each pick is a new line", async () => {
  const addresses = [{ address: "192.168.1.20:7879", label: "your local network (en0)" }, { address: "100.90.1.2:7879", label: "Tailscale (utun4)" }];
  const sent = [];
  await page.route("**/api/machine/let-in", route => route.fulfill(json({ on: true, open: true, place: "vm", problem: null, command: null, undo: null, addresses, address: addresses[0].address })));
  await page.route("**/api/machine/pair/offer", route => {
    const { address } = JSON.parse(route.request().postData());
    sent.push(address);
    route.fulfill(json({ line: `skein-pair://${address}/AAAA-BBBB-CCCC-DDDD-EEE${sent.length}`, code: "", address, expires_at: Math.floor(Date.now() / 1000) + 600 }));
  });
  await a.open();
  await page.locator("#omaddr").selectOption(addresses[1].address);
  await soon(a, '[data-omtext="line"]', "skein-pair://100.90.1.2:7879/");
  if ((await page.locator("#omaddr").inputValue()) !== addresses[1].address) throw new Error("the pick is not what is shown");
  if (JSON.stringify(sent) !== JSON.stringify([addresses[1].address])) throw new Error(`asked for ${JSON.stringify(sent)}`);
  if (process.env.SKEIN_NEXT_SHOT) await shots("line");
  await page.unroute("**/api/machine/let-in");
});
await check("where only the computer around the fleet can open the port, its command is shown and the address is typed", async () => {
  const command = "sbx ports skein-fleet --publish 0.0.0.0:7879:7879";
  await page.route("**/api/machine/let-in", route => route.fulfill(json({ on: true, open: true, place: "sbx", problem: null, command, undo: "sbx ports skein-fleet --unpublish 0.0.0.0:7879:7879", addresses: [], address: null })));
  await page.evaluate(() => { OM.pair.offered = null; });
  await a.open();
  await soon(a, '[data-omtext="command"]', command);
  await page.locator("#omaddr").fill("mini-01.local");
  await page.locator("#omnew").click();
  await soon(a, '[data-omtext="line"]', "skein-pair://mini-01.local/");
  if (process.env.SKEIN_NEXT_SHOT) await shots("command");
  await page.unroute("**/api/machine/let-in");
  await page.unroute("**/api/machine/pair/offer");
  await page.evaluate(() => { OM.pair.offered = null; });
});
async function shots(name) {
  for (const [w, h] of [[1440, 1000], [390, 844]]) {
    await page.setViewportSize({ width: w, height: h });
    await page.waitForTimeout(300);
    await page.screenshot({ path: path.join(process.env.SKEIN_NEXT_SHOT, `${name}-${w}.png`), fullPage: true });
  }
  await page.setViewportSize({ width: 1440, height: 1000 });
}
const sw = key => page.locator(`#othermachines button[data-fs="${key}"]`);
const saidSoon = (key, w) => soon(a, `#othermachines [data-fssaid="${key}"]`, w);
await check("Takes jobs saves alone, and the status answer reports it", async () => {
  if ((await sw("takes_jobs").getAttribute("aria-checked")) !== "false") throw new Error("it reads on on a fresh install");
  await sw("takes_jobs").click();
  await saidSoon("takes_jobs", "Saved.");
  if (JSON.stringify(saves) !== JSON.stringify([{ takes_jobs: true }])) throw new Error(`sent ${JSON.stringify(saves)}`);
  if (stored().takes_jobs !== true) throw new Error("config.json does not have it on");
  const status = await page.evaluate(async () => (await fetch("/api/machine/status")).json());
  if (status.takes_jobs !== true) throw new Error(`the status answer is ${JSON.stringify(status)}`);
});

// From here one record is written to disk by hand, with nothing at its address.
const machineDir = path.join(home, "private", "machine");
fs.writeFileSync(path.join(machineDir, "peers.json"), "[]");
await a.open();
// Port 1 on loopback, where nothing answers: the server's look at its peers (every ten seconds,
// SKEIN-1741) and Forget's notice to the other machine (SKEIN-1777) both reach nothing, and say so.
const PEER = { fleet_id: "fleet-m3max", name: "m3-max", address: "127.0.0.1:1", paired_at: 1_765_000_000, fingerprint: "ab".repeat(32) };
const peersOnDisk = () => { try { return JSON.parse(fs.readFileSync(path.join(machineDir, "peers.json"), "utf8")); } catch { return []; } };
const deletes = [];
page.on("request", req => { if (req.method() === "DELETE") deletes.push(req.url()); });
const dialogs = [];
page.on("dialog", d => { dialogs.push(d.message()); d.dismiss().catch(() => {}); });
await check("a pairing that takes is said, and the machine is listed from the real peers answer", async () => {
  await page.route("**/api/machine/pair/join", route => {
    fs.writeFileSync(path.join(machineDir, "peers.json"), JSON.stringify([PEER]));
    route.fulfill(json({ peer: PEER }));
  });
  await page.locator("#omjoinline").fill("skein-pair://127.0.0.1:1/1111-1111-1111-1111-1111");
  await page.locator("#omjoingo").click();
  if (!(await until(async () => (await text("#fspairsaid")) === "Paired with m3-max."))) throw new Error(`the page said ${JSON.stringify(await text("#fspairsaid"))}`);
  if (!(await until(async () => (await text("#fspeers")).includes("m3-max · 127.0.0.1:1, paired ")))) throw new Error(`Paired machines reads ${JSON.stringify(await text("#fspeers"))}`);
  want(await text(`#othermachines [data-peerheard="${PEER.fleet_id}"]`), "Not heard from yet.", "the machine's status line");
  await page.unroute("**/api/machine/pair/join");
});
const forgetButton = () => page.locator(`#othermachines button[data-fsforget="${PEER.fleet_id}"]`);
await check("Forget asks in the page, with what it costs and what the other machine keeps, and Keep it leaves the pairing", async () => {
  await forgetButton().click();
  const asked = await text(`#othermachines [data-peer="${PEER.fleet_id}"]`);
  want(asked, "Forget m3-max? This machine deletes its record of m3-max. To work with m3-max again, pair again with a new line, at both machines.", "the question");
  want(asked, "m3-max is told, and forgets this machine too. If it cannot be reached now, it is forgotten here all the same.", "the other side's half");
  if (await forgetButton().count()) throw new Error("Forget is still offered beside the question");
  await page.locator(`#othermachines button[data-fsforgetkeep="${PEER.fleet_id}"]`).click();
  if (deletes.length) throw new Error(`asking sent ${deletes.join(", ")}`);
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
  if (peersOnDisk().length !== 1) throw new Error("Keep it removed the pairing");
  if ((await forgetButton().count()) !== 1) throw new Error("Forget is not offered again after Keep it");
});
await check("Forget removes the record here, and says the other machine could not be told", async () => {
  await forgetButton().click();
  await page.locator(`#othermachines button[data-fsforgetgo="${PEER.fleet_id}"]`).click();
  if (!(await until(async () => /^Forgot m3-max, but it could not be told \(nothing answered at 127\.0\.0\.1:1 .*[^.]\)\. It still lists this machine until it next reaches this one, or until you forget this one in its own Settings, Other machines\.$/.test(await text("#fsforgetsaid"))))) {
    throw new Error(`the page said ${JSON.stringify(await text("#fsforgetsaid"))}`);
  }
  if (deletes.length !== 1 || !deletes[0].endsWith(`/api/machine/peers/${PEER.fleet_id}`)) throw new Error(`sent ${JSON.stringify(deletes)}`);
  if (peersOnDisk().length) throw new Error(`peers.json still has ${JSON.stringify(peersOnDisk())}`);
  want(await text("#fspeers"), "None yet.", "Paired machines");
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
});
// What the page draws of a peer's status and of a machine that forgot this one (SKEIN-1741,
// SKEIN-1777). A fixture server has no second machine to hear from, so the peers answer is the
// route's shape, faked in the browser; the two-server test in tests/server/pair.rs holds the real
// answer, and Dismiss is the real DELETE against a real note on disk.
const NOTE = { fleet_id: "fleet-mini01", name: "mini-01", at: 1_765_000_100 };
await check("a paired machine's line carries its status with its age, and a machine that forgot this one is said and dismissed", async () => {
  const status = { fleet_id: "fleet-air", machine: "air", arch: "aarch64", cores: 8, cores_free: 6, holds_repos: true, takes_jobs: true };
  fs.writeFileSync(path.join(machineDir, "forgotten-by.json"), JSON.stringify([NOTE]));
  await page.route("**/api/machine/peers", async route => {
    if (route.request().method() !== "GET") return route.fallback();
    const real = JSON.parse(await (await route.fetch()).text());
    route.fulfill(json({ ...real, peers: [{ fleet_id: "fleet-air", name: "air", address: "10.0.0.3:7879", paired_at: 1_765_000_000, fingerprint: "ab", heard: { at: 1_765_000_200, ago: 4, status: { ...status, protocol: real.protocol }, missed_at: null, missed: null } }] }));
  });
  await page.locator('.setnav [data-setting="cost"]').click();
  await page.locator('.setnav [data-setting="machines"]').click();
  if (!(await until(async () => (await page.locator('#othermachines [data-peerheard="fleet-air"]').count()) === 1))) throw new Error(`no status line: ${JSON.stringify(await text("#fspeers"))}`);
  want(await text('#othermachines [data-peerheard="fleet-air"]'), "Seen 4 s ago · aarch64 · 8 cores, 6 free · takes jobs.", "air's status");
  want(await text(`#othermachines [data-forgottenby="${NOTE.fleet_id}"]`), "mini-01 forgot this machine on ", "the note");
  await page.unroute("**/api/machine/peers");
  deletes.length = 0;
  await page.locator(`#othermachines button[data-fsdismiss="${NOTE.fleet_id}"]`).click();
  if (!(await until(async () => (await page.locator(`#othermachines [data-forgottenby="${NOTE.fleet_id}"]`).count()) === 0))) throw new Error("the note is still drawn after Dismiss");
  if (deletes.length !== 1 || !deletes[0].endsWith(`/api/machine/peers/${NOTE.fleet_id}`)) throw new Error(`sent ${JSON.stringify(deletes)}`);
  const left = JSON.parse(fs.readFileSync(path.join(machineDir, "forgotten-by.json"), "utf8"));
  if (left.length) throw new Error(`forgotten-by.json still has ${JSON.stringify(left)}`);
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
});
// The real answer for a damaged record on disk, on the page and in the Forget that follows a mend.
// Broken by: the route answering an empty list for a file it cannot read, or the page not drawing
// `peers_unread`; and by the page dropping `visiting_kept` from a forget's answer.
await check("paired machines skein cannot read are said where they are listed, never as none", async () => {
  const file = path.join(machineDir, "peers.json");
  const again = async () => {
    await page.locator('.setnav [data-setting="cost"]').click();
    await page.locator('.setnav [data-setting="machines"]').click();
  };
  const torn = JSON.stringify([PEER]).slice(0, 20);
  fs.writeFileSync(file, torn);
  await again();
  if (!(await until(async () => (await page.locator("#fspeersunread").count()) === 1))) throw new Error(`Paired machines reads ${JSON.stringify(await text("#fspeers"))}`);
  want(await text("#fspeers"), "Skein cannot read which machines are paired with this one (parsing ", "what is wrong");
  if ((await text("#fspeers")).includes("None yet.")) throw new Error("it still says there are none");
  if (fs.readFileSync(file, "utf8") !== torn) throw new Error("the damaged record was written over");
  fs.writeFileSync(file, JSON.stringify([PEER]));
  await again();
  if (!(await until(async () => (await forgetButton().count()) === 1))) throw new Error("the machine is not listed once the file reads again");
});
await check("what could not be removed with a forgotten machine is said", async () => {
  await page.route(`**/api/machine/peers/${PEER.fleet_id}`, route => route.fulfill(json({ forgotten: PEER, told: { told: "yes" }, tunnel: null, visiting_kept: ["visiting-f1-amber: it would not stop"] })));
  await forgetButton().click();
  await page.locator(`#othermachines button[data-fsforgetgo="${PEER.fleet_id}"]`).click();
  const words = "Forgot m3-max, and told it: it no longer lists this machine. Not everything it had here was removed: visiting-f1-amber: it would not stop.";
  if (!(await until(async () => (await text("#fsforgetsaid")) === words))) throw new Error(`the page said ${JSON.stringify(await text("#fsforgetsaid"))}`);
  await page.unroute(`**/api/machine/peers/${PEER.fleet_id}`);
  fs.writeFileSync(path.join(machineDir, "peers.json"), "[]");
});
await check("the pages raised no errors", () => {
  for (const m of [a, b]) {
    m.page.seen.sayBlips();
    if (m.page.seen.errors.length) throw new Error(m.page.seen.errors.slice(0, 5).join(" | "));
  }
});

const failed = report({ log: a.log });
if (failed.length) {
  for (const m of [a, b]) await m.page.screenshot({ path: path.join(m.root, "failure.png"), fullPage: true }).catch(() => {});
  console.log(`fixtures kept for inspection: ${a.root} ${b.root}`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([a.root, b.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);
