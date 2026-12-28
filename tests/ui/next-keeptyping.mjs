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
// The checks under "an answer that lands between two keys" hold one answer back and let it through
// between two keys, so what each proves does not depend on when anything arrives. Every one fails on
// the page as it was before them: the parts inside a part not told what they show (`data-subject`),
// a pressed field replaced before the focus reaches it, and plain keys read by where they landed
// rather than by `keyIsTyped`.
//
// The checks under "a press that leaves a field" fail when `redraw` does not keep what is pressed
// (`rdPressed` never set); with only the button kept, and not the label in it, the second fails.
//
// The checks under "a save answered while its field is typed in", and next-repo.mjs's of the same,
// fail when `rdStays` does not look at a field's last save (the answer draws over what was typed).
//
// Under "a form typed in while what it sent is out": the memory file fails when `saveMemory` puts
// the saved text in `MM.draft` whatever was typed since; the pairing code when `fsPair` writes what
// it sent back into its fields; the identity form when its fields are not `readonly` while it is out;
// the Inbox item when `ibSend` moves the selection on whatever item is open.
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
const ask = (id, question, ago, options = []) => fs.writeFileSync(path.join(outbox, `${id}.json`),
  JSON.stringify({ schema: 1, id, kind: "question", at: iso(now - ago), body: { question, options, asked: iso(now - ago) } }));
const FIRST = "Which branch should the release cut from?";
const SECOND = "May I drop the old fixtures?";
ask("q-00000001", FIRST, 9 * min);
ask("q-00000002", SECOND, 8 * min);
// One with numbered answers, for the check of a digit typed into an answer whose field has gone.
const PICK = "Merge it now?";
ask("q-00000003", PICK, 7 * min, ["Yes", "No"]);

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
  if (!(await until(async () => (await question(SECOND).count()) === 1))) throw new Error("the questions are not listed");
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

console.log("\nan answer that lands between two keys");
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
// Holds every GET of `url` from now on until `release`, then answers each as the server does, or
// with what `change` makes of that.
const hold = async (url, change = x => x) => {
  let open = null;
  const gate = new Promise(res => { open = res; });
  let asked = 0;
  const on = async route => {
    if (route.request().method() !== "GET") return route.fallback();
    asked++;
    await gate;
    const real = await route.fetch();
    await route.fulfill(json(change(await real.json())));
  };
  await page.route(url, on);
  return { asked: () => until(() => asked > 0), release: () => open(), end: () => page.unroute(url, on) };
};
// Marks the element at `sel`, and says whether it has been replaced since.
const mark = sel => page.evaluate(q => { window.__marked = document.querySelector(q); }, sel);
const replaced = () => until(() => page.evaluate(() => !window.__marked.isConnected));
const holds = async (sel, id, text) => {
  const got = await page.locator(sel).inputValue();
  if (got !== text) throw new Error(`the field reads ${JSON.stringify(got)}, not ${JSON.stringify(text)}`);
  if (id && (await focusedId()) !== id) throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
};
const paletteOpen = () => page.evaluate(() => document.getElementById("pal").classList.contains("open"));
// Each check here starts on a page loaded afresh, so one that leaves the palette open or a field
// without the focus does not fail the next. So does no word kept over the load (typed.js).
const afresh = async () => {
  await page.evaluate(() => sessionStorage.clear());
  await page.goto(`${base}/`, { waitUntil: "domcontentloaded" });
  if (!(await until(async () => (await page.locator("#railbody").innerText()).includes("alpha")))) throw new Error("the page did not load");
};
const openMemory = async () => {
  await page.locator("#palbtn").click();
  await page.locator("#pal-input").fill("alpha memories");
  await page.keyboard.press("Enter");
  if (!(await until(() => page.locator("#mradd").isVisible()))) throw new Error("no Add a rule on the Memory page");
};
const LIST = "**/api/repos/alpha/memory", RULES = "**/api/repos/alpha/rules";
await check("a rule begun before the memory files are listed keeps its keys when the list opens the first file and the rules are read again", async () => {
  // Held from before the page loads: it opens again on the place it was left on.
  const list = await hold(LIST);
  await afresh();
  await openMemory();
  await page.locator("#mradd").click();
  await page.keyboard.type("narrate ");
  const rules = await hold(RULES);
  await page.evaluate(() => { loadSharedRules(); });
  if (!(await list.asked()) || !(await rules.asked())) throw new Error("the list or the rules were not asked for, so this proves nothing");
  if (await page.locator("#memname").count()) throw new Error("a file is open already, so this proves nothing");
  list.release();
  if (!(await until(() => page.locator("#memtext").isVisible()))) throw new Error("no file opened, so this proves nothing");
  await page.keyboard.type("before ");
  await mark("#memrules .rhd");
  rules.release();
  if (!(await replaced())) throw new Error("the rules were not drawn again, so this proves nothing");
  await page.keyboard.type("acting");
  await holds("#mrdraft", "mrdraft", "narrate before acting");
  if (await paletteOpen()) throw new Error("a letter of the rule opened the palette");
  await list.end(); await rules.end();
});
await check("a rule gone back to after Check again keeps its keys when the rules' answer lands", async () => {
  await afresh();
  await openMemory();
  await page.locator("#mradd").click();
  if (!(await until(() => page.locator("#memtext").isVisible()))) throw new Error("no file opened");
  const list = await hold(LIST, l => ({ ...l, historyNote: "a line that was not there" }));
  const rules = await hold(RULES);
  await page.locator("#memagain").click();
  if (!(await list.asked()) || !(await rules.asked())) throw new Error("the list or the rules were not asked for, so this proves nothing");
  await mark("#memrules");
  list.release();
  if (!(await replaced())) throw new Error("the page was not drawn again, so this proves nothing");
  await page.locator("#mrdraft").click();
  await page.keyboard.type("run ");
  await mark("#memrules .rhd");
  rules.release();
  if (!(await replaced())) throw new Error("the rules were not drawn again, so this proves nothing");
  await page.keyboard.type("on main");
  await holds("#mrdraft", "mrdraft", "run on main");
  await list.end(); await rules.end();
});
await check("a rule being written stays when the rules cannot be read again, which is said above it", async () => {
  await afresh();
  await openMemory();
  await page.locator("#mradd").click();
  await page.keyboard.type("no ");
  const rules = await hold(RULES, r => ({ ...r, repo: "beta" }));
  await page.evaluate(() => { loadSharedRules(); });
  if (!(await rules.asked())) throw new Error("the rules were not asked for, so this proves nothing");
  await mark("#memrules .rhd");
  rules.release();
  if (!(await replaced())) throw new Error("the rules were not drawn again, so this proves nothing");
  await page.keyboard.type("noise");
  await holds("#mrdraft", "mrdraft", "no noise");
  const said = await page.locator("#mrsaid").innerText();
  if (said !== "The rules could not be read again: skein answered for another repo, so nothing is shown.") throw new Error(`it says ${JSON.stringify(said)}`);
  await rules.end();
  await page.keyboard.press("Escape");
});
await check("the name typed to delete a box keeps its keys when its settings are read again", async () => {
  await page.route(`**/api/boxes/${BOX}/unpushed`, route => route.fulfill(json({ known: true, commits: 0, changes: 0, stashes: 0, from: "box" })));
  await afresh();
  await page.evaluate(n => openBox(n), BOX);
  await page.locator("#boxsetbtn").click();
  await page.locator("#bsdel").click();
  await page.locator("#bstyped").click();
  await page.keyboard.type("alpha");
  const settings = await hold(`**/api/boxes/${BOX}/settings`);
  await page.evaluate(n => { loadBoxSettings(n); }, BOX);
  if (!(await settings.asked())) throw new Error("the settings were not asked for, so this proves nothing");
  // Marked by hand too, so the panel is one whose markup is no longer what was drawn.
  await page.evaluate(() => { document.querySelector("#boxset .bshead").setAttribute("data-poke", "1"); });
  await mark("#boxset .bshead");
  settings.release();
  if (!(await replaced())) throw new Error("the settings were not drawn again, so this proves nothing");
  await page.keyboard.type("-mai");
  await holds("#bstyped", "bstyped", "alpha-mai");
  await settings.end();
  await page.locator("#bsclose").click();
});
await check("a connection's fields keep what is typed while its last change is saved, and none of it reaches another connection's", async () => {
  await afresh();
  const conn = (id, label) => ({ id, label, gateway_url: `https://${id}.example.com`, token_set: true, ready: true, repos: [] });
  const status = label => ({ connections: [conn("one", label), conn("two", "Second")] });
  let save = null;
  const saved = new Promise(res => { save = res; });
  const posts = [];
  await page.route("**/api/sync", route => route.fulfill(json(status("First"))));
  await page.route("**/api/sync/connections", async route => { posts.push(route.request().postDataJSON()); await saved; await route.fulfill(json(status("Renamed"))); });
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="tracking"]').click();
  const field = (id, f) => `#tracking [data-conn="${id}"] input[data-field="${f}"]`;
  if (!(await until(async () => (await page.locator(field("two", "token")).count()) === 1))) throw new Error("the two connections are not listed");
  await page.locator(field("one", "label")).fill("Renamed");
  await page.locator(field("one", "token")).click();
  if (!(await until(() => posts.length === 1))) throw new Error("the change was not saved, so this proves nothing");
  await page.keyboard.type("plane_");
  await mark("#tracking .phead");
  save();
  if (!(await replaced())) throw new Error("the cards were not drawn again, so this proves nothing");
  await page.keyboard.type("api_new");
  await holds(field("one", "token"), "", "plane_api_new");
  const other = await page.locator(field("two", "token")).inputValue();
  if (other !== "") throw new Error(`the other connection's token field reads ${JSON.stringify(other)}`);
});
console.log("\na press that leaves a field");
await check("the press on Remove that leaves a changed connection's field opens its question", async () => {
  await afresh();
  await page.unroute("**/api/sync/connections");
  await page.route("**/api/sync/connections", () => {});   // the save is never answered
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="tracking"]').click();
  const remove = '#tracking [data-conn="one"] [data-trk="remove"]';
  if (!(await until(async () => (await page.locator(remove).count()) === 1))) throw new Error("the connection is not listed");
  await page.locator('#tracking [data-conn="one"] input[data-field="label"]').fill("Again");
  await mark("#tracking .phead");
  await page.locator(remove).click();
  if (!(await replaced())) throw new Error("leaving the field drew nothing, so this proves nothing");
  if (!(await until(() => page.locator('#tracking [data-conn="one"] [data-ask="remove"]').isVisible(), 2000))) throw new Error("the press went nowhere");
});
await check("a press on the words inside a button counts when the part is drawn again under it", async () => {
  await afresh();
  await page.locator("#nav-inbox").click();
  if (!(await until(async () => (await question(PICK).count()) === 1))) throw new Error("the question is not listed");
  await question(PICK).click();
  const words = page.locator('#inboxdetail [data-choice="0"] .ot');
  if (!(await until(() => words.isVisible()))) throw new Error("no answers to press");
  // The click is taken before the page answers with it: what is asked is only whether it comes.
  await page.evaluate(() => {
    window.__clicked = [];
    window.addEventListener("click", e => { e.stopImmediatePropagation(); window.__clicked.push(e.target.closest("[data-choice]")?.dataset.choice); }, { capture: true, once: true });
  });
  const at = await words.boundingBox();
  await page.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
  await page.mouse.down();
  const drawn = await page.evaluate(() => {
    const part = document.getElementById("inboxdetail");
    const was = [...part.querySelectorAll("*")].find(n => !n.querySelector("[data-choice]") && !n.closest("[data-choice]"));
    was.setAttribute("data-poke", "1");
    renderInbox();
    return !was.isConnected;
  });
  await page.mouse.up();
  if (!drawn) throw new Error("the question was not drawn again, so this proves nothing");
  const clicked = await page.evaluate(() => window.__clicked);
  if (JSON.stringify(clicked) !== '["0"]') throw new Error(`the press gave ${JSON.stringify(clicked)}`);
});
await check("the identities filter keeps its keys when a form on the page closes", async () => {
  await afresh();
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="identities"]').click();
  if (!(await until(() => page.locator("#idsfilter").isVisible()))) throw new Error("no filter");
  await page.evaluate(() => { IDS.form = { kind: "read", cred: "", repos: [] }; drawIds(); });
  if (!(await until(async () => (await page.locator("#idsreadtoken").count()) === 1))) throw new Error("no form is open, so this proves nothing");
  await page.locator("#idsfilter").click();
  await page.keyboard.type("wo");
  await page.evaluate(() => { IDS.form = null; drawIds(); });
  if (await page.locator("#idsreadtoken").count()) throw new Error("the form is still open, so this proves nothing");
  await page.keyboard.type("rk");
  await holds("#idsfilter", "idsfilter", "work");
});
// The question goes while its answer is typed (its box withdrew it), so its field goes too, and
// nothing is selected until the person chooses. The letters are the page's keys once more, so they
// are what the rest of the answer must not press.
await check("the rest of an answer whose question is withdrawn presses nothing, until Escape gives the keys back", async () => {
  await afresh();
  await page.locator("#nav-inbox").click();
  if (!(await until(async () => (await question(PICK).count()) === 1 && (await question(FIRST).count()) === 1))) throw new Error("the questions are not listed");
  await question(FIRST).click();
  await page.locator("#inboxreply").click();
  await page.keyboard.type("cut ");
  const sends = [];
  const onSend = r => { if (r.method() !== "GET") sends.push(`${r.method()} ${new URL(r.url()).pathname}`); };
  page.on("request", onSend);
  await page.evaluate(pick => {
    const take = takeQueue;
    takeQueue = body => take({ ...body, waiting: ((body && body.waiting) || []).filter(w => JSON.stringify(w).includes(pick)) });
    takeQueue({ waiting: NX.queue, standing: NX.standing });
  }, PICK);
  if (!(await until(async () => (await page.locator("#inboxgone").count()) === 1))) throw new Error(`the pane does not say the question went: ${await page.locator("#inboxdetail").innerText()}`);
  await page.keyboard.type("1n/?r");
  await page.waitForTimeout(300);
  if (sends.length) throw new Error(`a digit of the answer sent ${sends.join(", ")}`);
  if (await paletteOpen()) throw new Error("a letter of the answer opened the palette");
  if (await focusedId()) throw new Error(`a key of the answer moved the focus to ${await focusedId()}`);
  await page.keyboard.press("Escape");
  await page.keyboard.press("n");
  if (!(await paletteOpen())) throw new Error("after Escape, n does not open the palette");
  await page.keyboard.press("Escape");
  page.off("request", onSend);
});

console.log("\na save answered while its field is typed in");
// SKEIN-2051, the pages beside a repo's that save a field as it is changed; a repo's own page is
// next-repo.mjs's. Each save is held at the browser's edge and let through once more is typed.
const holdPost = async (url, answer = route => route.continue()) => {
  let open = null;
  const gate = new Promise(res => { open = res; });
  const posts = [];
  const on = async route => {
    if (route.request().method() !== "POST") return route.fallback();
    posts.push(JSON.parse(route.request().postData() || "null"));
    await gate;
    await answer(route, posts.length);
  };
  await page.route(url, on);
  return { posts, release: () => open(), end: () => page.unroute(url, on) };
};
const drawnAs = (sel, v) => until(() => page.evaluate(([s, want]) => document.querySelector(s)?.defaultValue === want, [sel, v]));
const saysSaved = async (sel, what) => { if (!(await until(async () => /^Saved/.test(await page.locator(sel).innerText())))) throw new Error(`${what} says ${JSON.stringify(await page.locator(sel).innerText())}`); };
const openSetting = async key => {
  await page.locator("#nav-settings").click();
  await page.locator(`.setnav [data-setting="${key}"]`).click();
};
await check("a Fleet setting typed in while its save is out keeps the text through the page being drawn again, and saves it when it is left", async () => {
  await afresh();
  await openSetting("fleet");
  const sel = '#fleetset [data-fs="box_memory_max"]';
  if (!(await until(() => page.locator(sel).isVisible()))) throw new Error("no memory ceiling field");
  const save = await holdPost("**/api/settings");
  await page.locator(sel).fill("6g");
  await page.locator(sel).press("Enter");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  // Enter leaves the field on this page.
  await page.locator(sel).click();
  await page.keyboard.press("Home");
  await page.keyboard.type("1");
  save.release();
  if (!(await drawnAs(sel, "6g"))) throw new Error("the answer was not drawn");
  if ((await page.locator(sel).inputValue()) !== "16g") throw new Error(`the field reads ${await page.locator(sel).inputValue()}`);
  if ((await caret())[0] !== 1) throw new Error(`the caret is at ${await caret()}`);
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 2))) throw new Error("leaving the field saved nothing");
  if (save.posts[1].box_memory_max !== "16g") throw new Error(`it sent ${JSON.stringify(save.posts[1])}`);
  if (!(await drawnAs(sel, "16g"))) throw new Error("the second answer was not drawn");
  await save.end();
});
const TRACK = "**/api/sync/connections";
await check("a new connection's token begun while its URL is being saved stays in its card, and is saved to that connection", async () => {
  // The real server's connections from here, not what the checks above stood in for them.
  await page.unroute("**/api/sync");
  await page.unroute(TRACK);
  await afresh();
  await openSetting("tracking");
  await page.locator("#trkadd").click();
  const save = await holdPost(TRACK);
  await page.locator('#tracking [data-conn=""] [data-field="gateway_url"]').fill("https://plane.example.com");
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  await page.keyboard.type("skein-test-");
  save.release();
  const card = '#tracking [data-conn]:not([data-conn=""])';
  if (!(await until(async () => (await page.locator(card).count()) === 1))) throw new Error("the connection was not drawn");
  await page.keyboard.type("token");
  await holds(`${card} [data-field="token"]`, null, "skein-test-token");
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 2))) throw new Error("leaving the token saved nothing");
  const id = await page.locator(card).getAttribute("data-conn");
  if (save.posts[1].id !== id || save.posts[1].token !== "skein-test-token") throw new Error("the token was not sent to the connection just made");
  if (!(await until(async () => (await page.locator(`${card} [data-field="token"]`).inputValue()) === ""))) throw new Error("the saved token stayed on the page");
  if ((await page.locator("#tracking [data-conn]").count()) !== 1) throw new Error("a second connection was made");
  await save.end();
});
// Each field with what is sent first and what is typed after it.
for (const [f, what, first, more] of [["gateway_url", "URL", "https://plane.example.net", ".au"], ["label", "name", "Team", " backlog"]]) await check(`a connection's ${what} typed on while it is being saved stays, and is saved when it is left`, async () => {
  const sel = `#tracking [data-conn] [data-field="${f}"]`;
  const save = await holdPost(TRACK);
  await page.locator(sel).fill(first);
  await page.locator(sel).press("Enter");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  await page.keyboard.press("End");
  await page.keyboard.type(more);
  save.release();
  if (!(await drawnAs(sel, first))) throw new Error("the answer was not drawn");
  await holds(sel, null, first + more);
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 2))) throw new Error("leaving it saved nothing");
  if (save.posts[1][f] !== first + more) throw new Error("the second save did not carry it");
  if (!(await drawnAs(sel, first + more))) throw new Error("the second answer was not drawn");
  await save.end();
});
await check("a read of the connections that began before a save or a Forget puts nothing old back when it lands after it", async () => {
  const field = '#tracking [data-conn] [data-field="label"]', forget = '#tracking [data-conn] [data-trk="forget"]';
  // The page's own read, answered with what the server had when it was asked and handed over later.
  const oldRead = async () => {
    let taken = null, open = null;
    const has = new Promise(res => { taken = res; }), gate = new Promise(res => { open = res; });
    const on = async route => {
      const response = await route.fetch();
      taken();
      await gate;
      await route.fulfill({ response });
    };
    await page.route("**/api/sync", on);
    await page.evaluate(() => { window.__read = loadTracking(); });
    await has;
    return async () => { open(); await page.evaluate(() => window.__read); await page.unroute("**/api/sync", on); };
  };
  let land = await oldRead();
  await page.locator(field).fill("Newer");
  await page.locator(field).blur();
  if (!(await drawnAs(field, "Newer"))) throw new Error("the save was not drawn");
  await land();
  if ((await page.locator(field).inputValue()) !== "Newer") throw new Error(`the name went back to ${JSON.stringify(await page.locator(field).inputValue())}`);
  if ((await page.locator(forget).count()) !== 1) throw new Error("the connection has no token to forget");
  land = await oldRead();
  await page.locator(forget).click();
  await page.locator("#tracking [data-trktyped]").fill("Newer");
  await page.locator('#tracking [data-trk="forget-go"]').click();
  if (!(await until(async () => (await page.locator("#tracking [data-said]").innerText()).startsWith("Its token is forgotten")))) throw new Error(`it says ${JSON.stringify(await page.locator("#tracking [data-said]").innerText())}`);
  await land();
  if (await page.locator(forget).count()) throw new Error("the forgotten token is shown as stored again");
});
// One of a box's settings as the server answers it (`src/bin/skein-server/boxsettings.rs`).
const setRow = (key, kind, value, placeholder) => ({ key, label: key, when: "", kind, value, placeholder });
await check("a box's setting typed in while its save is out keeps the text and saves it when it is left, and a refusal is said and loses nothing", async () => {
  // The server's side is stood in for: this box is a listening socket and nothing more.
  let kept = "";
  const get = route => route.request().method() === "GET" ? route.fulfill(json({ settings: [setRow("disk", "text", kept, "unlimited")] })) : route.fallback();
  await page.route(`**/api/boxes/${BOX}/settings`, get);
  await afresh();
  await page.locator(`#railbody [data-box="${BOX}"]`).first().click();
  await page.locator("#boxsetbtn").click();
  const sel = '#boxset [data-set="disk"]', row = '#boxset [data-said="disk"]';
  if (!(await until(() => page.locator(sel).isVisible()))) throw new Error("no disk field");
  let refuse = false;
  const save = await holdPost(`**/api/boxes/${BOX}/settings`, (route, n) => {
    if (refuse) return route.fulfill({ status: 400, contentType: "text/plain", body: "not a size" });
    kept = save.posts[n - 1].value;
    return route.fulfill({ status: 204, body: "" });
  });
  await page.locator(sel).fill("1");
  await page.locator(sel).press("Enter");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  await page.keyboard.press("End");
  await page.keyboard.type("0g");
  save.release();
  if (!(await drawnAs(sel, "1"))) throw new Error("the answer was not drawn");
  await saysSaved(row, "the disk");
  await holds(sel, null, "10g");
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 2))) throw new Error("leaving the field saved nothing");
  if (save.posts[1].value !== "10g") throw new Error(`it sent ${JSON.stringify(save.posts[1])}`);
  if (!(await drawnAs(sel, "10g"))) throw new Error("the second answer was not drawn");
  refuse = true;
  await page.locator(sel).fill("lots");
  await page.locator(sel).press("Enter");
  if (!(await until(async () => (await page.locator(row).innerText()) === "Not saved: not a size"))) throw new Error(`the disk says ${JSON.stringify(await page.locator(row).innerText())}`);
  await holds(sel, null, "lots");
  await save.end();
  await page.unroute(`**/api/boxes/${BOX}/settings`, get);
});
await check("a box's Commit as is typed on while it is being saved, and a refusal that lands on another box's settings is a notice", async () => {
  let kept = ["", ""];
  const get = route => route.request().method() === "GET"
    ? route.fulfill(json({ settings: [setRow("identity", "pair", kept, ["name", "email"]), setRow("disk", "text", "", "unlimited")] })) : route.fallback();
  await page.route("**/api/boxes/*/settings", get);
  await afresh();
  await page.locator(`#railbody [data-box="${BOX}"]`).first().click();
  if (!(await until(() => page.locator("#boxsetbtn").isVisible()))) throw new Error("the box did not open");
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  const name = '#boxset [data-set="identity"][data-i="0"]', email = '#boxset [data-set="identity"][data-i="1"]';
  if (!(await until(() => page.locator(name).isVisible()))) throw new Error("no Commit as fields");
  const save = await holdPost(`**/api/boxes/${BOX}/settings`, (route, n) => {
    kept = save.posts[n - 1].value;
    return route.fulfill({ status: 204, body: "" });
  });
  await page.locator(name).fill("A");
  await page.locator(name).press("Enter");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  await page.keyboard.press("End");
  await page.keyboard.type(" Dev");
  save.release();
  if (!(await drawnAs(name, "A"))) throw new Error("the answer was not drawn");
  await holds(name, null, "A Dev");
  await page.keyboard.press("Tab");
  if (!(await until(() => save.posts.length === 2))) throw new Error("leaving the name saved nothing");
  if (save.posts[1].value[0] !== "A Dev") throw new Error(`it sent ${JSON.stringify(save.posts[1])}`);
  await page.locator(email).fill("dev@example.test");
  await page.locator(email).blur();
  if (!(await until(() => save.posts.length === 3))) throw new Error("leaving the email saved nothing");
  if (JSON.stringify(save.posts[2]) !== JSON.stringify({ setting: "identity", value: ["A Dev", "dev@example.test"] })) throw new Error(`it sent ${JSON.stringify(save.posts[2])}`);
  await save.end();
  // Left for another box while a save is out.
  const refused = await holdPost(`**/api/boxes/${BOX}/settings`, route => route.fulfill({ status: 400, contentType: "text/plain", body: "not a size" }));
  await page.locator('#boxset [data-set="disk"]').fill("lots");
  await page.locator('#boxset [data-set="disk"]').blur();
  if (!(await until(() => refused.posts.length === 1))) throw new Error("the disk was not sent");
  await page.locator('#railbody [data-box="alpha-1"]').first().click();
  if (!(await until(async () => (await page.locator("#boxset .bshead").innerText()).includes("alpha-1") && (await page.locator('#boxset [data-set="disk"]').count()) === 1))) throw new Error("the other box's settings did not open");
  refused.release();
  const want = `In ${BOX}'s settings: Not saved: not a size`;
  if (!(await until(async () => (await page.locator("#notices .ntext").allInnerTexts()).includes(want)))) throw new Error(`the notices are ${JSON.stringify(await page.locator("#notices .ntext").allInnerTexts())}`);
  if ((await page.locator('#boxset [data-said="disk"]').innerText()) !== "") throw new Error("the other box's row says it");
  await refused.end();
  await page.unroute("**/api/boxes/*/settings", get);
});

console.log("\na form typed in while what it sent is out");
await check("a memory file typed in after Save keeps the text as a change not saved yet, and Save saves it", async () => {
  await afresh();
  await openMemory();
  await page.locator('#memlist .mmrow[data-mem="gates.md"]').click();
  const sel = "#memtext";
  if (!(await until(async () => (await page.locator("#memname").innerText()) === "gates.md" && (await page.locator(sel).count()) === 1))) throw new Error("the file did not open");
  const save = await holdPost("**/api/repos/alpha/memory/file");
  await page.locator(sel).fill("Run the gates");
  await page.locator("#memsave").click();
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was saved");
  await page.locator(sel).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(", then push");
  save.release();
  if (!(await until(async () => (await page.locator("#memsaid").innerText()).startsWith("Saved.")))) throw new Error(`it says ${JSON.stringify(await page.locator("#memsaid").innerText())}`);
  await holds(sel, "memtext", "Run the gates, then push");
  if (!(await page.locator("#memsaid").innerText()).includes("What you typed after that is not saved yet.")) throw new Error("it does not say the rest is not saved");
  if (await page.locator("#memsave").isDisabled()) throw new Error("Save is not offered for what was typed since");
  await page.locator("#memsave").click();
  if (!(await until(() => fs.readFileSync(path.join(memory, "gates.md"), "utf8") === "Run the gates, then push"))) throw new Error("the second Save did not write");
  if (!(await until(() => page.locator("#memsave").isDisabled()))) throw new Error("Save is still offered with nothing unsaved");
  await save.end();
});
await check("a pairing line typed while a pairing is out stays when it is refused, and when it is sent again for its tunnel", async () => {
  await afresh();
  await openSetting("machines");
  await page.locator("#omsshopen").click();
  let answer = { status: 502, contentType: "text/plain", body: "nothing answered" };
  let join = await holdPost("**/api/machine/pair/join", route => route.fulfill(answer));
  await page.locator("#omssh").fill("ssh://machine.example");
  await page.locator("#omjoinline").fill("0000");
  await page.locator("#omjoingo").click();
  if (!(await until(() => join.posts.length === 1))) throw new Error("nothing was sent");
  await page.locator("#omjoinline").click();
  await page.keyboard.press("End");
  await page.keyboard.type("-1111");
  join.release();
  if (!(await until(async () => (await page.locator("#fspairsaid").innerText()).startsWith("Not paired")))) throw new Error(`it says ${JSON.stringify(await page.locator("#fspairsaid").innerText())}`);
  await holds("#omjoinline", "omjoinline", "0000-1111");
  // Now one that waits for a tunnel: typed on while it waits, and sent again by the page as it was.
  let up = false;
  const look = route => route.fulfill(json({ up }));
  await page.route("**/api/machine/tunnel/up", look);
  answer = { status: 409, contentType: "application/json", body: JSON.stringify({ tunnel: { command: "ssh -N machine.example" } }) };
  await page.locator("#omjoingo").click();
  if (!(await until(async () => (await page.locator("#fsjoinwait").count()) === 1))) throw new Error("it does not wait for the tunnel");
  await page.locator("#omjoinline").click();
  await page.keyboard.press("End");
  await page.keyboard.type("-2222");
  answer = { status: 502, contentType: "text/plain", body: "nothing answered" };
  up = true;
  if (!(await until(() => join.posts.length === 3))) throw new Error("the pairing was not sent again when the tunnel was up");
  if (join.posts[2].line !== "0000-1111") throw new Error(`it was sent again as ${JSON.stringify(join.posts[2])}`);
  if (!(await until(async () => (await page.locator("#fspairsaid").innerText()).startsWith("Not paired")))) throw new Error("the second answer was not drawn");
  await holds("#omjoinline", "omjoinline", "0000-1111-2222");
  await join.end();
  await page.unroute("**/api/machine/tunnel/up", look);
});
await check("a form that closes when it is saved takes no keys while it is out, and takes them again when it is refused", async () => {
  await afresh();
  await openSetting("identities");
  await page.locator("#idsnew").click();
  const save = await holdPost("**/api/fleet/identities", route => route.fulfill({ status: 400, contentType: "text/plain", body: "not that name" }));
  await page.locator("#idsname").fill("Client A");
  await page.locator("#idsname").press("Enter");
  if (!(await until(() => save.posts.length === 1))) throw new Error("nothing was sent");
  await page.keyboard.press("End");
  await page.keyboard.type(" and B");
  await holds("#idsname", "idsname", "Client A");
  save.release();
  if (!(await until(async () => (await page.locator("#identities").innerText()).includes("not that name")))) throw new Error("the refusal was not said");
  await page.keyboard.type(" and C");
  await holds("#idsname", "idsname", "Client A and C");
  await save.end();
});
await check("an Inbox item opened while another's answer is out stays open, with what is typed in it, when that answer lands", async () => {
  await afresh();
  await page.locator("#nav-inbox").click();
  for (const q of [PICK, FIRST]) if (!(await until(async () => (await question(q).count()) === 1))) throw new Error(`${q} is not listed`);
  await question(PICK).click();
  const save = await holdPost("**/api/**");
  await page.locator('#inboxdetail [data-choice="0"]').click();
  if (!(await until(() => save.posts.length === 1))) throw new Error("the answer was not sent");
  await question(FIRST).click();
  // What an earlier check wrote here outlives the reloads since.
  await page.locator("#inboxreply").fill("");
  await page.keyboard.type("only what");
  save.release();
  if (!(await until(async () => (await question(PICK).count()) === 0))) throw new Error("the answered question is still listed");
  await page.keyboard.type(" changed");
  const on = await page.locator("#inboxlist .qrow.on .qtext").innerText();
  if (!on.includes(FIRST)) throw new Error(`the page moved to ${JSON.stringify(on)}`);
  await holds("#inboxreply", "inboxreply", "only what changed");
  await save.end();
});

console.log("\na question the open page is told of");
// SKEIN-2051. `/api/fleet/asks` copies what the boxes have filed before it lists, so it can take a
// question before the server's outbox loop looks; `/api/queue` is asked just before, so the lists
// the Inbox is made from are held from before the question. Here because this page has the server's
// own event stream. Three, from another box, one after another: the stream sends the Inbox again
// each minute whatever happened, and one of them could land on that. What would make this fail:
// only the loop's own copy telling the open page.
await check("a question another reader copied first reaches the open page within seconds", async () => {
  await afresh();
  await page.locator("#nav-inbox").click();
  const dir = path.join(fleet, ".skein", "outbox", "alpha-2");
  fs.mkdirSync(dir, { recursive: true });
  const read = u => page.evaluate(url => readJson(url), u);
  for (const [n, q] of ["Ship it today?", "Tell the others?", "Close the milestone?"].entries()) {
    const id = `q-0000004${n}`, at = iso(Date.now());
    await read("/api/queue");
    // Whole at once, as a box writes one: read half written, it is taken for a broken one.
    const beside = path.join(dir, `.${id}.tmp`);
    fs.writeFileSync(beside, JSON.stringify({ schema: 1, id, kind: "question", at, body: { question: q, options: [], asked: at } }));
    fs.renameSync(beside, path.join(dir, `${id}.json`));
    if (!((await read("/api/fleet/asks")) || []).some(a => a.id === id)) throw new Error("the question was not listed, so this proves nothing");
    if (!(await until(async () => (await question(q).count()) === 1, 10000))) throw new Error(`the page does not list ${JSON.stringify(q)}`);
  }
});

console.log("\nthe add dialog");
await afresh();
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
