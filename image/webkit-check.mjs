// Run by image/webkit-check.sh inside the unpacked image, as `agent`, from a directory where the
// `playwright` package and its WebKit build are installed. Launches WebKit headless, loads one page
// from a local server in Playwright's "iPhone 15" profile, and fails unless the page saw that
// profile: its viewport width, a device pixel ratio of 3, touch, and an iPhone user agent.
import { createRequire } from "node:module";
import http from "node:http";
import path from "node:path";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { webkit, devices } = require("playwright");

const profile = devices["iPhone 15"];
if (!profile) throw new Error('this Playwright has no "iPhone 15" device profile');

const server = http.createServer((_req, res) => {
  res.setHeader("content-type", "text/html; charset=utf-8");
  res.end('<!doctype html><meta name="viewport" content="width=device-width"><title>skein</title><p>skein</p>');
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const url = `http://127.0.0.1:${server.address().port}/`;

const browser = await webkit.launch({ headless: true });
try {
  console.log(`webkit-check: WebKit ${browser.version()} launched headless`);
  const context = await browser.newContext({ ...profile });
  const page = await context.newPage();
  const response = await page.goto(url);
  if (!response || response.status() !== 200) throw new Error(`loading ${url} gave ${response && response.status()}`);
  const seen = await page.evaluate(() => ({
    width: window.innerWidth,
    ratio: window.devicePixelRatio,
    touch: "ontouchstart" in window,
    agent: navigator.userAgent,
    text: document.body.textContent,
  }));
  const shot = await page.screenshot();
  console.log(`webkit-check: iPhone 15 page: ${JSON.stringify(seen)}, screenshot ${shot.length} bytes`);
  const wrong = [];
  if (seen.width !== profile.viewport.width) wrong.push(`width ${seen.width}, not ${profile.viewport.width}`);
  if (seen.ratio !== profile.deviceScaleFactor) wrong.push(`ratio ${seen.ratio}, not ${profile.deviceScaleFactor}`);
  if (!seen.touch) wrong.push("no touch");
  if (!seen.agent.includes("iPhone")) wrong.push(`user agent ${seen.agent}`);
  if (seen.text !== "skein") wrong.push(`page text ${JSON.stringify(seen.text)}`);
  if (shot.length < 1000) wrong.push(`a ${shot.length}-byte screenshot`);
  if (wrong.length) throw new Error(`the page did not see the iPhone 15 profile: ${wrong.join("; ")}`);
  console.log("webkit-check: PASS");
} finally {
  await browser.close();
  server.close();
}
