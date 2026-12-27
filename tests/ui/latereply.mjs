// A route handler still answering when the suite ends does not fail the suite (SKEIN-2133).
//
// loginban.mjs exited 1 after all its checks passed: its `/api/health` handler called `route.fulfill`
// without waiting for it, after the suite had taken the handlers away. Many handlers have that shape,
// so the harness says what becomes of such a reply (`REPLY_TOO_LATE`, harness/leaks.mjs), and this
// holds a request open until then, every time.
//
// Each case is a suite of its own, run as a child: what is under test is how a suite's process ends.
//
// # How each check is made to fail
//
// - The `REPLY_TOO_LATE` branch dropped from `quiesceOnExit`: the first two.
// - `quiesceOnExit([])` dropped from `ledger`: the same two, since these start no server.
// - Every rejection let through: "a failure of another kind still ends it".
// - `REPLY_TOO_LATE` matching the words with no call before them: "a fake that answers one request twice".
//
//   node tests/ui/latereply.mjs
import { spawnSync } from "node:child_process";
import http from "node:http";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { ledger } from "./harness/browser.mjs";

const END = {
  "takes its handlers away itself": async (browser, page, answer) => {
    await page.unrouteAll({ behavior: "ignoreErrors" });
    answer();
    await page.waitForTimeout(200);
    await browser.close();
  },
  "closes the browser on a handler asking the real server": async browser => {
    await browser.close();
  },
  "has a fake that answers twice": async browser => {
    await browser.close();
  },
  "ends on a failure of another kind": async (browser, page) => {
    Promise.reject(new Error("page.click: Target page, context or browser has been closed"));
    await page.waitForTimeout(200);
    await browser.close();
  },
};

if (process.argv[2]) {
  const { check, report } = ledger();
  const browser = await chromium.launch();
  const page = await browser.newPage();
  let answer, asked;
  const held = new Promise(r => { answer = r; });
  const started = new Promise(r => { asked = r; });
  await page.route("http://late.test/", route => route.fulfill({ contentType: "text/html", body: "<p>up</p>" }));
  await page.route("http://late.test/twice", async route => {
    asked();
    await route.fulfill({ body: "one" });
    route.fulfill({ body: "two" });
  });
  await page.route("http://late.test/slow", async route => {
    asked();
    await held;
    route.fulfill({ body: "late" });
  });
  // A server that takes the question and never answers it.
  const silent = http.createServer(() => asked());
  await new Promise(r => silent.listen(0, "127.0.0.1", r));
  await page.route("http://late.test/real", async route => {
    const real = await route.fetch({ url: `http://127.0.0.1:${silent.address().port}/` });
    route.fulfill({ response: real });
  });
  await check("the page asks", async () => {
    await page.goto("http://late.test/");
    const how = process.argv[2];
    const what = how.includes("real server") ? "/real" : how.includes("twice") ? "/twice" : "/slow";
    await page.evaluate(at => { fetch(at).catch(() => {}); }, what);
    await started;
    if (what === "/twice") await page.waitForTimeout(300);
  });
  const failed = report();
  await END[process.argv[2]](browser, page, answer);
  await new Promise(r => setTimeout(r, 200));
  process.exit(failed.length ? 1 : 0);
}

const { check, report } = ledger({ whole: true });
const ends = how => {
  const child = spawnSync(process.execPath, [fileURLToPath(import.meta.url), how], { encoding: "utf8", timeout: 60_000 });
  return { status: child.status, said: child.stdout + child.stderr };
};
for (const how of Object.keys(END).slice(0, 2)) {
  await check(`a suite that passed and ${how} is not failed by a late reply`, () => {
    const { status, said } = ends(how);
    if (!said.includes("all 1 checks passed")) throw new Error(`the child did not get to its end:\n${said}`);
    if (status !== 0) throw new Error(`it exited ${status}:\n${said}`);
    if (!said.includes("a fake reply had nowhere to go")) throw new Error(`no reply came late, so nothing was tested:\n${said}`);
  });
}
await check("a fake that answers one request twice while the suite runs ends it", () => {
  const { status, said } = ends("has a fake that answers twice");
  if (status !== 1 || !said.includes("Route is already handled!")) throw new Error(`it exited ${status}:\n${said}`);
});
await check("a failure of another kind still ends it", () => {
  const { status, said } = ends("ends on a failure of another kind");
  if (status !== 1 || !said.includes("page.click")) throw new Error(`it exited ${status}:\n${said}`);
});
process.exit(report().length ? 1 : 0);
