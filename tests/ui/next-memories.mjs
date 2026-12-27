// A repo's memory files at /next (SKEIN-1648), in a real browser against a real `skein-server`.
//
// Real, all of it: two repo records whose stores are directories in this fixture, the memory files
// in them, the four memory routes, and the git history skein keeps under the fixture's own
// `$SKEIN_HOME`. Two checks stand between the page and the server: one delays a real answer to
// order two of them, and one hands alpha's real answer back for beta. What a box does is done here the way a box does it: by writing the file in the
// store. What is asserted is the page, the store's file on disk, and the history's own log.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt (or the server, for the last one) and the suite run; the check
// named went red:
//
// - `memoryRows` without the index-first sort: "Memories on the repo's page lists that repo's files
//   and no other repo's, the index first".
// - "Check again" not reading the open file again: "a change a box made is on
//   the page after Check again, as a step from outside the cockpit".
// - memories.js sending the edit without `text`: "an edit is saved to the store's file and is the
//   owner's commit in the history".
// - memories.js sending an empty `base`: "a file that changed after it was opened is not
//   overwritten, and the text typed is kept".
// - `pickMemory` without its unsaved check: "leaving a file with unsaved changes is refused, not
//   silently dropped".
// - memories.js deleting on the first click: "Delete asks in the page, says what it costs, and Keep
//   deletes nothing".
// - `loadMemories` without its "is this still the repo on screen" return: "a late answer for the
//   repo just left is not drawn under the next repo's name".
// - `memoryIsFor` answering true for any repo: "an answer that names another repo is not drawn".
// - `valid_file_name` without its separator and `..` clauses (src/memories.rs): "the route refuses
//   a name that leaves the memory directory". The answer was then a 404, not the file: the name is
//   still opened through the directory without following a link, which the Rust tests assert.
// - the Memory page's add sending no `scope`, or `rulesSharedChoices` starting at every box: "the
//   Memory page sets a rule for every box and one for the repo, and each reaches its boxes"
//   (SKEIN-1525), sabotaged on CI.
//
//   node tests/ui/next-memories.mjs
import { chromium } from "playwright";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "d".repeat(64);
const FLEET = "skein-next-memories";

const root = freshFixture(fixtureRoot(), "skein-next-memories-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
const storeOf = id => path.join(root, "store", id);
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["alpha", "beta"].map(id => ({
  id, source: `https://github.com/acme/${id}.git`, work: path.join(root, "work", id), store: storeOf(id),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
const mem = (id, name) => path.join(storeOf(id), "memory", name);
fs.mkdirSync(path.join(storeOf("alpha"), "memory"), { recursive: true });
fs.mkdirSync(path.join(storeOf("beta"), "memory"), { recursive: true });
fs.writeFileSync(mem("alpha", "MEMORY.md"), "- [Gates](gates.md) — run them before a push\n");
fs.writeFileSync(mem("alpha", "gates.md"), "Run the gates before every push.\n");
fs.writeFileSync(mem("alpha", "Aside.md"), "A note the index does not name.\n");
fs.writeFileSync(mem("beta", "beta-only.md"), "This is beta's and nobody else's.\n");
// A box of each repo, as skein keeps its state: the rules the Memory page sets are copied into each
// one's `rules.jsonl`, which the box reads (SKEIN-1525).
const boxRules = b => path.join(home, "boxes", b, "rules.jsonl");
for (const b of ["alpha-main", "beta-main"]) fs.mkdirSync(path.join(home, "boxes", b), { recursive: true });
const keeps = (b, words) => { try { return fs.readFileSync(boxRules(b), "utf8").includes(words); } catch { return false; } };
// Beside the memory directory, where a name with `..` in it would reach.
fs.writeFileSync(path.join(storeOf("alpha"), "secret"), "the token\n");
// The history skein keeps for a repo, read with git itself: `<who> <subject>`, newest first.
const historyOf = id => {
  try {
    return execFileSync("git", ["--git-dir", path.join(home, "memory-history", id), "log", "--format=%an %s"], { encoding: "utf8" }).trim().split("\n").filter(Boolean);
  } catch { return []; }
};

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
// A delete or a refusal that used the browser's own dialog would show here.
const dialogs = [];
page.on("dialog", d => { dialogs.push(d.message()); d.dismiss().catch(() => {}); });

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();
const listed = () => page.locator("#memlist .mmrow").evaluateAll(els => els.map(e => e.dataset.mem));
const steps = () => page.locator("#memhist .mmstep .mmhw").allInnerTexts();
const editorHas = async want => (await visible("#memtext")) && (await page.locator("#memtext").inputValue()) === want;
const open = async name => {
  await page.locator(`#memlist .mmrow[data-mem="${name}"]`).click();
  if (!(await until(async () => (await visible("#memname")) && (await text("#memname")) === name && (await visible("#memhist"))))) throw new Error(`${name} did not open`);
};
const palette = async words => {
  await page.locator("#palbtn").click();
  await page.locator("#pal-input").fill(words);
  await page.keyboard.press("Enter");
};

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\na repo's memory files");
await check("Memories on the repo's page lists that repo's files and no other repo's, the index first", async () => {
  await page.locator('#railbody .rrepo[data-repo="alpha"] .rn').click();
  if (!(await until(() => visible("#place-repo.on #rpmem")))) throw new Error("the repo page has no Memories");
  await page.locator("#rpmem").click();
  // The list arrives after the page is drawn.
  if (!(await until(async () => (await listed()).length === 3))) throw new Error(`the list is ${JSON.stringify(await listed())}: ${await text("#mempage")}`);
  if (JSON.stringify(await listed()) !== JSON.stringify(["MEMORY.md", "Aside.md", "gates.md"])) throw new Error(`the list is ${await listed()}`);
  if ((await text("#mempage")).includes("beta-only")) throw new Error("beta's file is on alpha's page");
  if (!(await text('#memlist .mmrow[data-mem="Aside.md"]')).includes("not in the index")) throw new Error("a file the index does not name is not marked");
  if (!(await text("#memsub")).includes("3 files")) throw new Error(`the count reads ${await text("#memsub")}`);
});
await check("a file opens as its text, with a history that begins when skein first looked", async () => {
  await open("gates.md");
  if (!(await until(() => editorHas("Run the gates before every push.\n")))) throw new Error(`the editor holds ${JSON.stringify(await page.locator("#memtext").inputValue())}`);
  if (JSON.stringify(await steps()) !== JSON.stringify(["Here when skein began keeping history"])) throw new Error(`the history reads ${JSON.stringify(await steps())}`);
  if (!(await page.locator("#memsave").isDisabled())) throw new Error("Save is offered with nothing changed");
});
await check("a change a box made is on the page after Check again, as a step from outside the cockpit", async () => {
  fs.writeFileSync(mem("alpha", "gates.md"), "Run the gates, then clippy.\n");
  await page.locator("#memagain").click();
  if (!(await until(() => editorHas("Run the gates, then clippy.\n")))) throw new Error(`the editor still holds ${JSON.stringify(await page.locator("#memtext").inputValue())}`);
  if (!(await until(async () => (await steps()).length === 2))) throw new Error(`the history reads ${JSON.stringify(await steps())}`);
  if (!(await steps())[0].startsWith("Changed outside the cockpit")) throw new Error(`the newest step reads ${(await steps())[0]}`);
});
await check("an edit is saved to the store's file and is the owner's commit in the history", async () => {
  const before = historyOf("alpha").length;
  await page.locator("#memtext").fill("Run the gates, then clippy, then push.\n");
  if (await page.locator("#memsave").isDisabled()) throw new Error("Save is not offered for a change");
  await page.locator("#memsave").click();
  if (!(await until(async () => (await text("#memsaid")).startsWith("Saved.")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== "Run the gates, then clippy, then push.\n") throw new Error(`the store's file reads ${JSON.stringify(fs.readFileSync(mem("alpha", "gates.md"), "utf8"))}`);
  const hist = historyOf("alpha");
  if (hist.length !== before + 1 || hist[0] !== "owner edited gates.md in the cockpit") throw new Error(`the history is ${JSON.stringify(hist)}`);
  if ((await steps())[0] !== "You edited it here") throw new Error(`the newest step reads ${(await steps())[0]}`);
  if (!(await page.locator("#memsave").isDisabled())) throw new Error("Save is still offered after saving");
});
await check("a file that changed after it was opened is not overwritten, and the text typed is kept", async () => {
  fs.writeFileSync(mem("alpha", "gates.md"), "A box rewrote this meanwhile.\n");
  await page.locator("#memtext").fill("The owner's own words.\n");
  await page.locator("#memsave").click();
  if (!(await until(async () => (await text("#memsaid")).includes("changed after you opened it")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== "A box rewrote this meanwhile.\n") throw new Error("the box's text was overwritten");
  if (!(await editorHas("The owner's own words.\n"))) throw new Error("the text typed is gone from the editor");
  if (!(await until(async () => (await visible("#memtheirs")) && (await text("#memtheirs")).includes("A box rewrote this meanwhile.")))) throw new Error("what the file says now is not shown");
  // Saving again is the owner choosing their text over it.
  await page.locator("#memsave").click();
  if (!(await until(() => fs.readFileSync(mem("alpha", "gates.md"), "utf8") === "The owner's own words.\n"))) throw new Error("the second Save did not write");
  if (!(await until(async () => !(await visible("#memtheirs"))))) throw new Error("the other text is still shown after saving");
});
await check("leaving a file with unsaved changes is refused, not silently dropped", async () => {
  await until(async () => (await text("#memsaid")).startsWith("Saved."));
  await page.locator("#memtext").fill("half a thought");
  await page.locator('#memlist .mmrow[data-mem="Aside.md"]').click();
  if (!(await until(async () => (await text("#memsaid")).includes("changes that are not saved")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if ((await text("#memname")) !== "gates.md" || !(await editorHas("half a thought"))) throw new Error("the page left the file, or dropped what was typed");
  await page.locator("#memdiscard").click();
  if (!(await until(() => editorHas("The owner's own words.\n")))) throw new Error("Discard did not bring the saved text back");
});
// SKEIN-2072. What would make it fail: `openMemories` starting the other repo's page over what is
// typed, a memory file's text or a rule's.
await check("opening another repo's memories over text not saved shows this page and says so, and drops nothing", async () => {
  const beta = () => page.evaluate(() => openMemories("beta"));
  await page.locator("#memtext").fill("half a thought");
  await page.locator("#nav-inbox").click();
  await beta();
  if (!(await until(async () => (await text("#memsaid")).includes("gates.md has changes that are not saved")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (!(await visible("#place-memories.on")) || (await text("#memrepo")) !== "alpha" || !(await editorHas("half a thought"))) throw new Error("the page left alpha, or dropped what was typed");
  await page.locator("#memdiscard").click();
  await page.locator("#mradd").click();
  await page.locator("#mrdraft").fill("half a rule");
  await beta();
  if (!(await until(async () => (await text("#mrsaid")).includes("The rule you are writing is not saved")))) throw new Error(`it says ${JSON.stringify(await text("#mrsaid"))}`);
  if ((await text("#memrepo")) !== "alpha" || (await page.locator("#mrdraft").inputValue()) !== "half a rule") throw new Error("the page left alpha, or dropped the rule");
  await page.locator("#mrcancel").click();
  await beta();
  if (!(await until(async () => (await text("#memrepo")) === "beta"))) throw new Error("with nothing typed, beta's page did not open");
  await page.evaluate(() => openMemories("alpha"));
  await open("gates.md");
});
// SKEIN-2097. What would make it fail: the refusal said over the earlier version, which has neither.
await check("another file asked for from an earlier version, with text not saved, shows the text with Save and Discard", async () => {
  await page.locator("#memtext").fill("half a thought");
  await page.locator("#memhist .mmstep").last().click();
  if (!(await until(() => visible("#mempast")))) throw new Error("the earlier version is not shown");
  await page.locator('#memlist .mmrow[data-mem="Aside.md"]').click();
  if (!(await until(async () => (await text("#memsaid")).includes("Save or discard them first")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (!(await visible("#memsave")) || !(await visible("#memdiscard"))) throw new Error("it says to save or discard, with neither to press");
  if (!(await editorHas("half a thought"))) throw new Error("what was typed is gone");
  await page.locator("#memdiscard").click();
  if (!(await until(() => editorHas("The owner's own words.\n")))) throw new Error("Discard did not bring the saved text back");
});
await check("a step in the history shows how the file read then, and puts that version back", async () => {
  await page.locator("#memhist .mmstep").last().click();
  if (!(await until(async () => (await visible("#mempast")) && (await text("#mempast")).includes("Run the gates before every push.")))) throw new Error("the first version is not shown");
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== "The owner's own words.\n") throw new Error("looking at a version changed the file");
  await page.locator("#memputback").click();
  if (!(await until(async () => (await text("#memsaid")).startsWith("Put back.")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== "Run the gates before every push.\n") throw new Error("the version was not written to the store");
  if (!(await editorHas("Run the gates before every push.\n"))) throw new Error("the editor does not hold the version put back");
});
// SKEIN-2163. What would make it fail: the version put back in the place of text nobody saved.
await check("a version is not put back over text not saved, which is shown with Save and Discard", async () => {
  await page.locator("#memtext").fill("half a thought");
  await page.locator("#memhist .mmstep").last().click();
  if (!(await until(() => visible("#memputback")))) throw new Error("the earlier version is not shown");
  const before = fs.readFileSync(mem("alpha", "gates.md"), "utf8");
  await page.locator("#memputback").click();
  if (!(await until(async () => (await text("#memsaid")).includes("Save or discard them first")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (!(await visible("#memsave")) || !(await editorHas("half a thought"))) throw new Error("what was typed is not on screen with Save");
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== before) throw new Error("the version was written");
  await page.locator("#memdiscard").click();
});
await check("Delete asks in the page, says what it costs, and Keep deletes nothing", async () => {
  await page.locator("#memdel").click();
  if (!(await until(() => visible("#memdelbox")))) throw new Error("no confirmation in the page");
  if (!fs.existsSync(mem("alpha", "gates.md"))) throw new Error("the file went on the first click");
  const says = await text("#memdelbox");
  if (!says.includes("Every box of alpha stops seeing gates.md") || !says.includes("MEMORY.md still names it")) throw new Error(`it says ${JSON.stringify(says)}`);
  await page.locator("#memdelkeep").click();
  if (await visible("#memdelbox")) throw new Error("Keep did not close the confirmation");
  if (!fs.existsSync(mem("alpha", "gates.md"))) throw new Error("Keep deleted the file");
  if (dialogs.length) throw new Error(`the browser's own dialog was used: ${dialogs}`);
});
await check("a confirmed delete removes the store's file, is the owner's commit, and leaves the history to put it back from", async () => {
  await page.locator("#memdel").click();
  await page.locator("#memdelgo").click();
  if (!(await until(() => !fs.existsSync(mem("alpha", "gates.md"))))) throw new Error("the file is still in the store");
  if (!(await until(async () => (await text("#memsaid")).includes("gates.md is deleted")))) throw new Error(`it says ${JSON.stringify(await text("#memsaid"))}`);
  if (historyOf("alpha")[0] !== "owner deleted gates.md in the cockpit") throw new Error(`the history is ${JSON.stringify(historyOf("alpha").slice(0, 2))}`);
  if (!(await until(async () => (await page.locator('#memlist .mmrow.gone[data-mem="gates.md"]').count()) === 1))) throw new Error(`the list is ${JSON.stringify(await text("#memlist"))}`);
  if (!(await until(async () => (await steps())[0] === "You deleted it here"))) throw new Error(`the newest step reads ${(await steps())[0]}`);
  if (await visible("#memtext")) throw new Error("a deleted file still has an editor");
  // Back from its history.
  await page.locator("#memhist .mmstep").nth(1).click();
  if (!(await until(() => visible("#memputback")))) throw new Error("the version before the delete cannot be put back");
  await page.locator("#memputback").click();
  if (!(await until(() => fs.existsSync(mem("alpha", "gates.md"))))) throw new Error("the file was not put back");
  if (fs.readFileSync(mem("alpha", "gates.md"), "utf8") !== "Run the gates before every push.\n") throw new Error("it came back with other text");
  if (!(await until(async () => (await page.locator("#memlist .mmrow.gone").count()) === 0))) throw new Error("it is still listed as deleted");
  if (dialogs.length) throw new Error(`the browser's own dialog was used: ${dialogs}`);
});
await check("a late answer for the repo just left is not drawn under the next repo's name", async () => {
  let release;
  const held = new Promise(res => { release = res; });
  let asked = false, passed;
  const answered = new Promise(res => { passed = res; });
  await page.route("**/api/repos/alpha/memory", async route => { asked = true; await held; await route.continue().catch(() => {}); passed(); });
  await palette("beta memories");
  if (!(await until(async () => JSON.stringify(await listed()) === JSON.stringify(["beta-only.md"])))) throw new Error(`beta's list is ${JSON.stringify(await listed())}`);
  await palette("alpha memories");
  if (!(await until(() => asked))) throw new Error("alpha's list was not asked for");
  await palette("beta memories");
  if (!(await until(async () => (await text("#memrepo")) === "beta" && JSON.stringify(await listed()) === JSON.stringify(["beta-only.md"])))) throw new Error("beta's page did not come back");
  release();
  await answered;
  await page.unroute("**/api/repos/alpha/memory");
  // The held answer has now arrived; the page must still be beta's.
  await page.waitForTimeout(600);
  if (JSON.stringify(await listed()) !== JSON.stringify(["beta-only.md"]) || (await text("#mempage")).includes("gates.md")) throw new Error(`alpha's files are under beta's name: ${JSON.stringify(await listed())}`);
});
await check("an answer that names another repo is not drawn", async () => {
  // The one thing faked: alpha's own listing, handed back for beta.
  await page.route("**/api/repos/beta/memory", async route => {
    const alpha = await (await page.request.get(`${base}/api/repos/alpha/memory`, { headers: { authorization: `Bearer ${API_TOKEN}` } })).text();
    route.fulfill({ status: 200, contentType: "application/json", body: alpha });
  });
  await page.locator("#memagain").click();
  if (!(await until(async () => (await visible("#memnote")) && (await text("#memnote")).includes("answered for another repo")))) throw new Error(`the page reads ${JSON.stringify(await text("#mempage"))}`);
  if ((await listed()).length) throw new Error(`another repo's files are listed: ${await listed()}`);
  await page.unroute("**/api/repos/beta/memory");
  await page.locator("#memagain").click();
  if (!(await until(async () => JSON.stringify(await listed()) === JSON.stringify(["beta-only.md"])))) throw new Error("beta's own list did not come back");
});
await check("the route refuses a name that leaves the memory directory", async () => {
  const got = await page.evaluate(async () => {
    const out = [];
    for (const name of ["../secret", "sub/../../secret", ".."]) {
      const q = encodeURIComponent(name);
      const r = await fetch(`/api/repos/alpha/memory/file?name=${q}`);
      out.push([r.status, await r.text()]);
    }
    const w = await fetch("/api/repos/alpha/memory/file", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "../secret", text: "mine", base: "" }) });
    out.push([w.status, await w.text()]);
    const d = await fetch("/api/repos/alpha/memory/file", { method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "../secret", base: "" }) });
    out.push([d.status, await d.text()]);
    return out;
  });
  for (const [status, body] of got) {
    if (status !== 400) throw new Error(`a traversal was answered ${status}: ${body}`);
    if (body.includes("the token")) throw new Error("the secret was read");
  }
  if (fs.readFileSync(path.join(storeOf("alpha"), "secret"), "utf8") !== "the token\n") throw new Error("the secret was written or deleted");
});
await check("a reload comes back to the same repo's memories", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(async () => (await visible("#place-memories.on #memrepo")) && (await text("#memrepo")) === "beta"))) throw new Error("the page did not come back to beta's memories");
  if (!(await until(async () => JSON.stringify(await listed()) === JSON.stringify(["beta-only.md"])))) throw new Error(`the list is ${JSON.stringify(await listed())}`);
});

console.log("\nthe rules for more than one box");
await check("the Memory page sets a rule for every box and one for the repo, and each reaches its boxes", async () => {
  if (!(await until(async () => (await visible("#mrperson")) && (await text("#mrperson")).includes("None yet")))) throw new Error(`the rules read ${await text("#memrules")}`);
  const reach = async () => page.locator('#mrform input[name="mrscope"]').evaluateAll(xs => xs.map(x => `${x.value}${x.checked ? "*" : ""}`));
  await page.locator("#mradd").click();
  if (JSON.stringify(await reach()) !== JSON.stringify(["repo*", "person"])) throw new Error(`the add offers ${JSON.stringify(await reach())}`);
  await page.locator("#mrdraft").fill("run clippy before a push");
  await page.locator("#mrgo").click();
  if (!(await until(async () => (await text("#mrrepo")).includes("run clippy before a push")))) throw new Error(`the repo's rules read ${await text("#mrrepo")}: ${await text("#mrsaid")}`);
  if (!keeps("beta-main", "run clippy before a push")) throw new Error("beta's box was not given beta's rule");
  if (keeps("alpha-main", "run clippy before a push")) throw new Error("alpha's box was given beta's rule");

  await page.locator("#mradd").click();
  await page.locator('#mrform input[name="mrscope"][value="person"]').check();
  await page.locator("#mrdraft").fill("narrate before acting");
  await page.locator("#mrdraft").press("Control+Enter");
  if (!(await until(async () => (await text("#mrperson")).includes("narrate before acting")))) throw new Error(`every box's rules read ${await text("#mrperson")}: ${await text("#mrsaid")}`);
  if (!keeps("alpha-main", "narrate before acting") || !keeps("beta-main", "narrate before acting")) throw new Error("a rule for every box did not reach both boxes");
  if (!fs.readFileSync(path.join(home, "rules", ".person.jsonl"), "utf8").includes("narrate before acting")) throw new Error("the person's record does not hold it");
});
await check("a repo's rule is widened to every box, and a retract asks first", async () => {
  await page.locator("#mrrepo [data-mrwiden]").click();
  if (!(await until(async () => (await text("#mrperson")).includes("run clippy before a push")))) throw new Error(`every box's rules read ${await text("#mrperson")}`);
  if (!(await text("#mrrepo")).includes("None yet")) throw new Error(`the repo's rules still read ${await text("#mrrepo")}`);
  if (!keeps("alpha-main", "run clippy before a push")) throw new Error("the widened rule did not reach alpha's box");
  const rows = () => page.locator("#mrperson .rule").count();
  await page.locator("#mrperson [data-mrretract]").first().click();
  if (!(await text('#mrperson [role="alertdialog"]')).includes("Every box, in every repo, stops keeping it")) throw new Error(`the confirmation reads ${await text("#mrperson")}`);
  await page.locator("#mrkeep").click();
  if ((await rows()) !== 2) throw new Error("Keep it retracted the rule");
  await page.locator("#mrperson [data-mrretract]").first().click();
  await page.locator("#mrgone").click();
  if (!(await until(async () => (await rows()) === 1))) throw new Error(`after the retract the rules read ${await text("#mrperson")}`);
  if (!(await text("#mrperson")).includes("No longer kept: 1 retracted.")) throw new Error(`it says ${await text("#mrperson")}`);
  if (!(await text("#mrrepo")).includes("No longer kept: 1 widened to every box.")) throw new Error(`the repo's list says ${await text("#mrrepo")}`);
});

console.log("\nthe rail's Memory entry (SKEIN-2025)");
await check("the rail's Memory entry opens the Memory page of the repo seen last, and is marked while it is open", async () => {
  await page.locator("#nav-inbox").click();
  if (!(await visible("#nav-memories"))) throw new Error("the rail has no Memory entry");
  if ((await text("#memorynote")) !== "beta") throw new Error(`the entry names ${JSON.stringify(await text("#memorynote"))}, want beta, the repo open last`);
  await page.locator("#nav-memories").click();
  if (!(await until(async () => (await visible("#place-memories.on #memrepo")) && (await text("#memrepo")) === "beta"))) throw new Error("the entry did not open beta's Memory page");
  if (!(await page.locator("#nav-memories").getAttribute("class")).includes("on")) throw new Error("the entry is not marked while its page is open");
  if (!(await until(async () => (await visible("#mrperson")) && (await text("#mrperson")).includes("No longer kept: 1 retracted.")))) throw new Error(`the rules for every box are not on the page it opened: ${await text("#memrules")}`);
});
await check("with no repo seen yet, the entry opens the first repo by name", async () => {
  await page.locator("#nav-inbox").click();
  await page.evaluate(() => { MM = memFresh(""); renderRail(); });
  if ((await text("#memorynote")) !== "alpha") throw new Error(`the entry names ${JSON.stringify(await text("#memorynote"))}, want alpha`);
  await page.locator("#nav-memories").click();
  if (!(await until(async () => (await visible("#place-memories.on #memrepo")) && (await text("#memrepo")) === "alpha"))) throw new Error("the entry did not open alpha's Memory page");
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-memories-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);
