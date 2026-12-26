// What still runs and belongs to no box, on the Fleet page (SKEIN-2126), in a real browser against
// real `skein-server`s.
//
// Real: the server's own pass at its start, over a cgroup tree of this fixture's and a stand-in
// docker, a script that answers `ps` and `inspect` and writes down everything it is asked. One
// server finds a leftover container and a deleted box's processes, one finds nothing, and one has a
// docker that does not answer. The machine's docker and cgroups are never asked. Only the later pass
// that finds nothing is told to the page rather than waited for: the server's next is ten minutes off.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `leftRunningPart()` gone from `renderFleet`: "… says the container and the deleted box's …".
// - `unowned_said` saying nothing for a docker that did not answer: "a Docker that did not answer …".
// - `leftRunning` drawing a panel for an empty answer: "nothing is drawn when nothing was found".
// - `leftRunningEnded` not asked, or the report not reading what ended: "a deleted box's processes …".
// - `leftRunningLooked` reading only once: "it goes when a later look finds nothing".
//
//   node tests/ui/next-leftrunning.mjs        SKEIN_LEFT_SHOTS=<dir> keeps a picture at each width
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "f".repeat(64);
const FLEET = "skein-next-leftrunning";
const MIB = 1024 * 1024;
const root = freshFixture(fixtureRoot(), "skein-next-leftrunning-ui");
const { check, report } = ledger();
const browser = await chromium.launch();
const logs = [];

// A server over a fleet of its own, whose docker prints `containers` or, given none, fails; and a
// page on it.
async function scene(name, { containers, processes }) {
  const home = path.join(root, name, "home");
  const fleet = path.join(root, name, "f");
  const cgroup = path.join(root, name, "cgroup");
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.mkdirSync(fleet, { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.mkdirSync(path.join(cgroup, "skein"), { recursive: true });
  // The container's memory is read through its init's cgroup, so this process stands for it.
  const mine = fs.readFileSync("/proc/self/cgroup", "utf8").match(/^0::\/?(.*)$/m)[1];
  fs.mkdirSync(path.join(cgroup, mine), { recursive: true });
  // Run in a box, that cgroup is the box's own, which this fleet then has to list or it is a deleted
  // box's too.
  const box = mine.match(/^skein\/([^/]+)/);
  if (box) fs.mkdirSync(path.join(fleet, box[1], "tree"), { recursive: true });
  fs.writeFileSync(path.join(cgroup, mine, "memory.current"), String(210 * MIB));
  if (processes) {
    const old = path.join(cgroup, "skein", "alpha-old");
    fs.mkdirSync(old);
    fs.writeFileSync(path.join(old, "cgroup.procs"), "11\n12\n13\n");
    fs.writeFileSync(path.join(old, "memory.current"), String(180 * MIB));
  }
  const asked = path.join(root, name, "docker-asked");
  const docker = path.join(root, name, "docker");
  fs.writeFileSync(docker, `#!/bin/sh
echo "$1" >> '${asked}'
${containers ? "" : "echo 'Cannot connect to the Docker daemon' >&2; exit 1"}
case $1 in
  ps) echo '${(containers || []).map((_, i) => `id${i}`).join(" ")}' ;;
  inspect) cat <<'END'
${(containers || []).map(c => `${JSON.stringify(`/${c.name}`)} ${JSON.stringify(c.box || "")} ${process.pid} ${c.disk}`).join("\n")}
END
  ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
  const door = await openDoor();
  const { log } = await startServer({
    door,
    token: API_TOKEN,
    env: {
      SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat",
      SKEIN_TEST_DOCKER: docker, SKEIN_TEST_CGROUP_ROOT: cgroup,
    },
  });
  logs.push(log);
  const base = `http://127.0.0.1:${door.port}`;
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, permissions: ["clipboard-read", "clipboard-write"] });
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.evaluate(() => go("fleet"));
  // The page has read what the server's first pass found, whatever that was.
  await page.waitForFunction(() => LR.seen !== "" && document.querySelector("#fleetlist .fmemory"), null, { timeout: 30000 });
  return { page, asked: () => fs.readFileSync(asked, "utf8").split("\n").filter(Boolean) };
}
const flat = s => s.replace(/\s+/g, " ").trim();

const found = await scene("found", { containers: [{ name: "pg-scratch", disk: 3 * 1024 * MIB }], processes: true });
const left = found.page.locator("#fleetleft");
for (const width of [1440, 390]) {
  await check(`at ${width} px Fleet says the container and the deleted box's processes, each with its commands`, async () => {
    await found.page.setViewportSize({ width, height: 900 });
    await left.waitFor();
    await left.scrollIntoViewIfNeeded();
    if (process.env.SKEIN_LEFT_SHOTS) await found.page.screenshot({ path: path.join(process.env.SKEIN_LEFT_SHOTS, `left-${width}.png`) });
    const said = flat(await left.innerText());
    for (const want of [
      "1 container belongs to no box skein can name: pg-scratch (210M memory, 3.0G on disk).",
      "alpha-old no longer exists, but 3 of its processes still run, using 180M of memory.",
      "Skein stops and deletes none of this.",
      "Skein looks for more every 10 minutes",
    ]) if (!said.includes(want)) throw new Error(`it does not say ${JSON.stringify(want)}: ${said}`);
    if (/cgroup/i.test(await left.locator("p").allInnerTexts().then(t => t.join(" ")))) throw new Error(`a person is told of cgroups: ${said}`);
    const commands = await left.locator(".rpcmd .mono").allInnerTexts();
    if (commands.length !== 4) throw new Error(`the commands are ${JSON.stringify(commands)}`);
    for (const [i, want] of [`docker stop pg-scratch`, `docker rm -f pg-scratch`, `find /sys/fs/cgroup/skein/alpha-old`, `alpha-old/cgroup.kill`].entries()) {
      if (!commands[i].includes(want)) throw new Error(`command ${i} is ${commands[i]}`);
    }
    if ((await left.locator(".flwarn").count()) !== 2) throw new Error("the two commands that destroy something are not the ones marked");
    const over = await left.evaluate(el => [...el.querySelectorAll("*")].filter(n => n.getBoundingClientRect().right > innerWidth + 1).map(n => n.className));
    if (over.length) throw new Error(`past the window's edge: ${JSON.stringify(over)}`);
  });
}
await check("its only buttons copy, and copy the command as shown", async () => {
  const buttons = await left.locator("button").allInnerTexts();
  if (buttons.length !== 4 || buttons.some(b => b !== "Copy")) throw new Error(`the buttons are ${JSON.stringify(buttons)}`);
  await left.locator("button").nth(3).click();
  await left.getByText("Copied").waitFor();
  const [copied, shown] = [await found.page.evaluate(() => navigator.clipboard.readText()), await left.locator(".rpcmd .mono").nth(3).textContent()];
  if (copied !== shown) throw new Error(`copied ${copied}, shown ${shown}`);
});
await check("docker was only ever asked what runs", async () => {
  const asked = found.asked();
  if (!asked.includes("inspect") || asked.some(v => v !== "ps" && v !== "inspect")) throw new Error(`docker was asked ${JSON.stringify(asked)}`);
});
await check("a deleted box's processes go from the list soon after they end, with no new look", async () => {
  const [asked, seen] = [found.asked().length, await found.page.evaluate(() => LR.seen)];
  fs.writeFileSync(path.join(root, "found", "cgroup", "skein", "alpha-old", "cgroup.procs"), "");
  await left.getByText("alpha-old").first().waitFor({ state: "detached", timeout: 9000 });
  if (!(await left.innerText()).includes("pg-scratch")) throw new Error("the container that still runs went too");
  if (found.asked().length !== asked || (await found.page.evaluate(() => LR.seen)) !== seen) throw new Error("docker was asked again");
});
await check("it goes when a later look finds nothing", async () => {
  await found.page.route("**/api/health", async route => {
    const real = await (await route.fetch()).json();
    route.fulfill({ contentType: "application/json", body: JSON.stringify({ ...real, unowned: [] }) });
  });
  await found.page.evaluate(() => takeReconcilers(NX.reconcilers.map(r => (r.name === "unowned" ? { ...r, last_ended: "2099-01-01T00:00:00Z" } : r))));
  await left.waitFor({ state: "detached" });
});

const none = await scene("none", { containers: [] });
await check("nothing is drawn when nothing was found", async () => {
  if (await none.page.locator("#fleetleft").count()) throw new Error(`it says ${await none.page.locator("#fleetleft").innerText()}`);
});

const silent = await scene("silent", { containers: null });
await check("a Docker that did not answer is said as that, with nothing to run", async () => {
  const said = flat(await silent.page.locator("#fleetleft").innerText());
  if (!said.includes("docker did not answer, so skein cannot say which containers belong to no box")) throw new Error(`it says ${said}`);
  if (await silent.page.locator("#fleetleft button").count()) throw new Error("it offers a command");
});
await check("the pages raised no errors", () => {
  for (const { page } of [found, none, silent]) {
    page.seen.sayBlips();
    if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
  }
});

const failed = report({ log: logs[0] });
if (failed.length) {
  const shot = path.join(root, "next-leftrunning-failure.png");
  await found.page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
const stillRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || stillRunning.length ? 1 : 0);
