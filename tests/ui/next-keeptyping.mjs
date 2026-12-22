// Typing on /next while the stream redraws the page under it (SKEIN-2030), in a real browser
// against a real `skein-server`.
//
// Every stream event redraws the page (`renderAll`, boot.js), and a part drawn by writing its
// markup whole used to replace the field being typed in: the caret left it, the keys after went
// nowhere, and text the page does not keep was lost. Every redrawn part now goes through
// `redraw` (redraw.js). Here boxes and questions arrive in the fixture's files while keys are
// typed one at a time, and each check first sees that the part was in fact rebuilt during the
// typing, so a run where nothing arrived cannot pass.
//
// # How each check was made to fail
//
// - `redraw` not putting back what was typed (its `f.value = was.now` gone), on CI: "a repo's
//   setting being typed keeps its text and its caret while boxes arrive" and "an answer being
//   typed keeps its text and its caret while questions arrive" (the field reads the keys typed
//   after the last redraw).
// - `rdAround` saying false every time, so the field being typed in is replaced by a copy with its
//   value, focus and caret put back (the first design), on CI: "a redraw at every step of a key,
//   twice over, leaves the text and the caret where the keys put them" (keys lost, or the caret one
//   place behind a letter).
// - `redraw` carrying values whatever the subject: "an answer typed for one question is not in
//   the next one's field, and is there on going back".
// - the `<select>` deferral gone: "an opened select is not rebuilt until its list closes, ...";
//   it held back for a select that only had the focus: "... and a select that only has the focus
//   holds nothing back", and next-repo.mjs's add dialog, whose mode buttons stopped answering.
//
//   node tests/ui/next-keeptyping.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "k".repeat(64);
const FLEET = "skein-next-keeptyping";
const BOX = "alpha-main";
const min = 60 * 1000;
const now = Date.now();
const iso = ms => new Date(ms).toISOString();

const root = freshFixture(fixtureRoot(), "skein-next-keeptyping-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "https://github.com/acme/alpha.git", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
// The repo's memory directory, which a box writes into while a rule is typed on the Memory page.
const memory = path.join(root, "store", "alpha", "memory");
fs.mkdirSync(memory, { recursive: true });
fs.writeFileSync(path.join(memory, "MEMORY.md"), "- [gates](gates.md)\n");
fs.writeFileSync(path.join(memory, "gates.md"), "Run the gates.\n");
const listeners = [];
const place = async name => {
  fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
  const l = net.createServer(c => c.destroy());
  await new Promise(res => l.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(l);
};
await place(BOX);
const outbox = path.join(fleet, ".skein", "outbox", BOX);
fs.mkdirSync(outbox, { recursive: true });
const ask = (id, question, ago) => fs.writeFileSync(path.join(outbox, `${id}.json`),
  JSON.stringify({ schema: 1, id, kind: "question", at: iso(now - ago), body: { question, options: [], asked: iso(now - ago) } }));
const FIRST = "Which branch should the release cut from?";
const SECOND = "May I drop the old fixtures?";
ask("q-00000001", FIRST, 9 * min);
ask("q-00000002", SECOND, 8 * min);

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat" },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
// How many times the part's children were replaced since the last call, by a MutationObserver
// the page carries.
const watch = sel => page.evaluate(s => {
  window.__rebuilt = 0;
  window.__watch?.disconnect();
  window.__watch = new MutationObserver(ms => { if (ms.some(m => m.type === "childList" && m.removedNodes.length)) window.__rebuilt++; });
  window.__watch.observe(document.querySelector(s), { childList: true });
}, sel);
const rebuilt = () => page.evaluate(() => window.__rebuilt);
// Types `text` a key at a time, `arrive(i)` called between keys so the page is redrawn under it.
const typeWhile = async (text, arrive) => {
  for (let i = 0; i < text.length; i++) {
    await page.keyboard.type(text[i]);
    if (i % 3 === 0) await arrive(i);
    await page.waitForTimeout(120);
  }
  await page.waitForTimeout(600);
};
// The Inbox's row for a question; the fixture's failed checks are listed beside them.
const question = text => page.locator("#inboxlist .qrow").filter({ has: page.locator(".qtext", { hasText: text }) });
const focusedId = () => page.evaluate(() => document.activeElement && document.activeElement.id);
const caret = () => page.evaluate(() => [document.activeElement.selectionStart, document.activeElement.selectionEnd]);

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\na repo's page");
await check("a repo's setting being typed keeps its text and its caret while boxes arrive", async () => {
  await page.locator('#railbody .rrepo[data-repo="alpha"] .rn').click();
  if (!(await until(() => page.locator("#rpbase").isVisible()))) throw new Error("no base branch field");
  await page.locator("#rpbase").click();
  await watch("#repopage");
  let n = 0;
  const text = "release/2026-12";
  await typeWhile(text, async () => { await place(`alpha-${++n}`); });
  const times = await rebuilt();
  if (!times) throw new Error("the repo's page was not redrawn while typing, so this proves nothing");
  const got = await page.locator("#rpbase").inputValue();
  if (got !== text) throw new Error(`after ${times} redraw(s) the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "rpbase") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
});

// A redraw can land anywhere between the keys: between a key's keydown and the text it inserts
// (Chromium takes them as separate events, and a stream message can run between), inside the input
// event, and twice in a row. The part is marked by hand first so each redraw rebuilds it, as one
// whose markup changed would be, and the page's own renderRepo draws it.
await check("a redraw at every step of a key, twice over, leaves the text and the caret where the keys put them", async () => {
  await page.locator("#rpbase").fill("");
  await page.locator("#rpbase").blur();
  await page.locator("#rpbase").click();
  await page.evaluate(() => {
    window.__rebuilt = 0;
    const again = () => {
      for (let i = 0; i < 2; i++) {
        repoEl.firstElementChild.setAttribute("data-poke", String(Math.random()));
        const was = repoEl.firstElementChild;
        renderRepo();
        if (repoEl.firstElementChild !== was) window.__rebuilt++;
      }
    };
    window.__pokes = ["keydown", "keypress", "beforeinput", "input", "keyup"].map(t => [t, again]);
    for (const [t, f] of window.__pokes) document.addEventListener(t, f, true);
  });
  const text = "feature/caret";
  try {
    for (const ch of text) await page.keyboard.type(ch);
  } finally {
    await page.evaluate(() => { for (const [t, f] of window.__pokes) document.removeEventListener(t, f, true); });
  }
  const times = await rebuilt();
  if (times < text.length) throw new Error(`the repo's page was rebuilt only ${times} time(s), so this proves little`);
  const got = await page.locator("#rpbase").inputValue();
  if (got !== text) throw new Error(`after ${times} rebuilds the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "rpbase") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
  await page.locator("#rpbase").fill("");
  await page.locator("#rpbase").blur();
});

console.log("\nthe Inbox");
await check("an answer being typed keeps its text and its caret while questions arrive", async () => {
  await page.locator("#nav-inbox").click();
  if (!(await until(async () => (await question(SECOND).count()) === 1))) throw new Error("the two questions are not listed");
  await question(FIRST).click();
  if (!(await until(() => page.locator("#inboxreply").isVisible()))) throw new Error("no reply field");
  await page.locator("#inboxreply").click();
  await watch("#inboxlist");
  let n = 10;
  const text = "cut it from main";
  await typeWhile(text, async () => { ++n; ask(`q-000000${n}`, `Question ${n}?`, (20 - n) * min); });
  const times = await rebuilt();
  if (!times) throw new Error("the Inbox was not redrawn while typing, so this proves nothing");
  const got = await page.locator("#inboxreply").inputValue();
  if (got !== text) throw new Error(`after ${times} redraw(s) the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "inboxreply") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
});
await check("an answer typed for one question is not in the next one's field, and is there on going back", async () => {
  await question(SECOND).click();
  if (!(await until(async () => (await page.locator("#inboxdetail").innerText()).includes(SECOND)))) throw new Error("the second question is not shown");
  const other = await page.locator("#inboxreply").inputValue();
  if (other !== "") throw new Error(`the second question's field reads ${JSON.stringify(other)}`);
  await question(FIRST).click();
  if (!(await until(async () => (await page.locator("#inboxreply").inputValue()) === "cut it from main"))) {
    throw new Error(`back on the first, its field reads ${JSON.stringify(await page.locator("#inboxreply").inputValue())}`);
  }
});

console.log("\nthe Memory page");
// The stream does not redraw the Memory page: a box's new file is read into the list alone
// (`refreshMemoryList`). What rebuilds the whole page, rule form and all, is the page's own read of
// it (`loadMemories`: opening it, Check again) and a file's answer arriving, so that read is what
// runs between the keys here, with a new file each time so the markup really changes.
await check("a rule being typed on the Memory page keeps its text and its caret while the page reads its files again", async () => {
  await page.locator("#palbtn").click();
  await page.locator("#pal-input").fill("alpha memories");
  await page.keyboard.press("Enter");
  if (!(await until(() => page.locator("#mradd").isVisible()))) throw new Error("no Add a rule on the Memory page");
  await page.locator("#mradd").click();
  if (!(await until(() => page.locator("#mrdraft").isVisible()))) throw new Error("no rule field");
  await page.locator("#mrdraft").click();
  await watch("#mempage");
  let n = 0;
  const text = "narrate before acting";
  await typeWhile(text, async () => {
    fs.writeFileSync(path.join(memory, `note-${++n}.md`), `note ${n}\n`);
    await page.evaluate(() => loadMemories());
  });
  const times = await rebuilt();
  if (!times) throw new Error("the Memory page was not redrawn while typing, so this proves nothing");
  const got = await page.locator("#mrdraft").inputValue();
  if (got !== text) throw new Error(`after ${times} redraw(s) the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "mrdraft") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
  await page.keyboard.press("Escape");
});

console.log("\nthe add dialog");
// The dialog is drawn again when a listing answers, a mode or start is chosen, or a field is typed
// in, and none of those waits for the person. Here it is redrawn on purpose at the worst moments: with
// the folder picker open, inside the file input's own input event (between the files being set and
// the change event that says so), and at every step of a key. Each redraw marks the dialog first so
// it is rebuilt, and counts one only if the dialog's header was replaced, so a redraw that did
// nothing cannot pass.
const picked = path.join(root, "pick", "site");
fs.mkdirSync(path.join(picked, "src"), { recursive: true });
fs.writeFileSync(path.join(picked, "README.md"), "hello\n");
fs.writeFileSync(path.join(picked, "src", "main.rs"), "fn main() {}\n");
const redrawAdd = () => page.evaluate(() => {
  const head = document.querySelector("#addrepo .rpchead");
  head.setAttribute("data-poke", String(Math.random()));
  renderAddRepo();
  return !head.isConnected;
});
const openLocalFolder = async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator('#arstart [data-arstart="folder"]').click();
  if (!(await until(async () => (await page.locator("#arfolderbtn").count()) === 1))) throw new Error("no Choose a folder");
};
const folderSays = () => page.locator("#arfoldersays").innerText();
const closeAdd = async () => {
  await page.keyboard.press("Escape");
  await until(async () => (await page.locator("#addrepo .rpcard").count()) === 0);
};
await check("a folder chosen while the dialog was redrawn under the open picker is the folder", async () => {
  await openLocalFolder();
  const chooser = page.waitForEvent("filechooser");
  await page.locator("#arfolderbtn").click();
  const picker = await chooser;
  if (!(await redrawAdd())) throw new Error("the dialog was not rebuilt, so this proves nothing");
  await picker.setFiles(picked);
  if (!(await until(async () => (await folderSays()).startsWith("2 files")))) throw new Error(`the folder reads ${JSON.stringify(await folderSays())}`);
  await closeAdd();
});
await check("a folder whose files land while the dialog is redrawn inside their input event is the folder", async () => {
  await openLocalFolder();
  await page.evaluate(() => {
    window.__redrawn = 0;
    window.__onPick = e => {
      if (e.target.id !== "arfolder") return;
      const head = document.querySelector("#addrepo .rpchead");
      head.setAttribute("data-poke", "1");
      renderAddRepo();
      if (!head.isConnected) window.__redrawn++;
    };
    document.addEventListener("input", window.__onPick, true);
  });
  try {
    await page.locator("#arfolder").setInputFiles(picked);
  } finally {
    await page.evaluate(() => document.removeEventListener("input", window.__onPick, true));
  }
  if (!(await page.evaluate(() => window.__redrawn))) throw new Error("the dialog was not rebuilt inside the input event, so this proves nothing");
  if (!(await until(async () => (await folderSays()).startsWith("2 files")))) throw new Error(`the folder reads ${JSON.stringify(await folderSays())}`);
  await closeAdd();
});
await check("a name typed in the dialog while it is redrawn at every step of a key keeps its text and its caret", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").click();
  await page.evaluate(() => {
    window.__redrawn = 0;
    const again = () => {
      for (let i = 0; i < 2; i++) {
        const head = document.querySelector("#addrepo .rpchead");
        head.setAttribute("data-poke", String(Math.random()));
        renderAddRepo();
        if (!head.isConnected) window.__redrawn++;
      }
    };
    window.__pokes = ["keydown", "keypress", "beforeinput", "input", "keyup"].map(t => [t, again]);
    for (const [t, f] of window.__pokes) document.addEventListener(t, f, true);
  });
  const text = "my-site";
  try {
    for (const ch of text) await page.keyboard.type(ch);
  } finally {
    await page.evaluate(() => { for (const [t, f] of window.__pokes) document.removeEventListener(t, f, true); });
  }
  const times = await page.evaluate(() => window.__redrawn);
  if (times < text.length) throw new Error(`the dialog was rebuilt only ${times} time(s), so this proves little`);
  const got = await page.locator("#arlname").inputValue();
  if (got !== text) throw new Error(`after ${times} rebuilds the name reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "arlname") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
  await closeAdd();
});

console.log("\nan open menu");
await check("an opened select is not rebuilt until its list closes, and a select that only has the focus holds nothing back", async () => {
  const got = await page.evaluate(async () => {
    const part = document.createElement("div");
    document.body.appendChild(part);
    const menu = n => `<select data-pick="x"><option value="a">a</option><option value="b">b</option></select><span>${n}</span>`;
    const said = () => part.querySelector("span").textContent;
    redraw(part, menu(1));
    // Focused only, as a dialog focuses its first control: the redraw goes ahead.
    part.querySelector("select").focus();
    redraw(part, menu(2));
    const focusedOnly = said();
    // Pressed, so its list is open: held back until the list closes.
    const opened = part.querySelector("select");
    opened.focus();
    opened.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    redraw(part, menu(3));
    const kept = part.querySelector("select") === opened && said() === "2";
    opened.blur();
    await new Promise(r => setTimeout(r, 50));
    const after = said();
    part.remove();
    return { focusedOnly, kept, after };
  });
  if (got.focusedOnly !== "2") throw new Error(`a select with the focus alone held the redraw back: the part reads ${JSON.stringify(got.focusedOnly)}`);
  if (!got.kept) throw new Error("the select was rebuilt while its list was open");
  if (got.after !== "3") throw new Error(`once closed the part reads ${JSON.stringify(got.after)}, not the last redraw`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-keeptyping-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
for (const l of listeners) l.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);
