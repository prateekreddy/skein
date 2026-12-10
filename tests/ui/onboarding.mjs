// A genuine first run, in the browser, with nothing on disk.
//
// Every other suite here starts from a fixture that has already been through onboarding: a repo in
// `repos.json`, a placement record, a box on the board. So the path a new person actually walks —
// open the cockpit, add a repo, launch the first box — was the one path no test had ever taken, and
// it is the one that broke. Reported as "it simply doesn't work when I launch box", after which
// driving the same flow from the CLI found nothing, because the CLI is not where it happens.
//
// So: no config.json, no repos.json, no registry — and a fake `sbx` that behaves the way a real one
// does on a machine that has never run skein. Then click through it.
//
// **The fleet sandbox is the one thing that IS already there, and that is the correction**
// (SKEIN-627). This fixture used to start with `sbx ls` empty and drive the create-fleet dialog on
// the way to the first box, which described a skein that existed before its fleet did. It does not:
// `bootstrap.sh` runs inside the sandbox, so the sandbox is made first and skein is started in it.
// A first run meets a fleet that already exists and a cockpit with nothing to ask about it —
// `fleet::fleet_exists` can only answer `Some(true)` about the fleet this process is standing in.
// What that leaves to protect is the negative: **launching a box must not create or size a fleet**,
// which is exactly what SKEIN-576 took out of `ensure_fleet`.
//
//   node tests/ui/onboarding.mjs
import { chromium } from "playwright";
import { spawnSync, execFileSync } from "node:child_process";
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger, seeing, settler } from "./harness/browser.mjs";
import { FIXTURE_BOX_AGENT, FIXTURE_HOME_SENTINEL, startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "t".repeat(64);
const authHeader = () => ({ Authorization: `Bearer ${API_TOKEN}` });

// ---------- a machine that has never run skein ----------
function makeFixture() {
  // NOT under /tmp: a box binds its own /tmp over the sandbox's, so a fleet root there would be
  // unreadable from outside — skein refuses it, correctly, and the first draft of this fixture spent
  // a run learning that.
  //
  // Anything a previous run left behind goes first. The suite deletes its own fixture on the way
  // out, so what survives is from a run that crashed or was interrupted — and each one is up to
  // ~180MB of cloned repo. Fifteen of them had accumulated to 356MB before anybody looked.
  //
  // That sweep used to justify itself with "somebody inspecting a kept fixture is not
  // simultaneously starting a new run", which stopped being true the moment the root became one
  // shared directory rather than a per-worktree `$CARGO_TARGET_DIR`. It is keyed on the pid now;
  // the argument is in `freshFixture`.
  //
  // It also used to read `targetDir()` rather than `<repo>/target` (UI-4), because
  // `$CARGO_TARGET_DIR` is the normal state on this box and on any CI with a cached target dir.
  // That reason held and the path still lost — see below.
  //
  // `fixtureRoot()` answers `$SKEIN_UI_FIXTURE_ROOT` or `/var/tmp/skein-uifix`, and NOT
  // `targetDir()` any more (SKEIN-603): a worktree path in this fleet is ~118 characters, so the
  // projection below could never fit under 108 from one, and every agent that touched this suite
  // spent the same twenty minutes discovering the same variable. Same rules either way — outside
  // `/tmp` and outside the box's `$HOME`, because `src/box-session.sh` refuses a box root under
  // either ("is under a path this box binds over").
  const target = fixtureRoot();
  // **A unix socket path is 108 bytes, and this fixture builds one of the longest skein makes.**
  //
  // The box's tmux socket is `<root>/fleet/<box>/session.sock`, so a deep `$CARGO_TARGET_DIR` — the
  // normal state on this box and on any CI with a cached target dir — puts it over the limit. The
  // launcher then dies with `error connecting to … (File name too long)`, and what a reader sees is
  // two checks failing about the BOARD and about PROVISIONING, on a machine where both work: an
  // environment limit wearing a product bug's clothes. Said here, once, in the words of the actual
  // cause. `mkdtemp` adds six characters to the prefix, which is why the projection is built rather
  // than measured off `root` (it does not exist yet).
  const projected = path.join(target, `ui-onboard-${process.pid}-XXXXXX`, "fleet", "my-project-main", "session.sock");
  if (Buffer.byteLength(projected) > 100) {
    throw new Error(
      `this fixture's box socket would be ${Buffer.byteLength(projected)} bytes and a unix socket `
      + `path is limited to 108:\n  ${projected}\nThe fixture root comes from $SKEIN_UI_FIXTURE_ROOT, `
      + `defaulting to /var/tmp/skein-uifix. Point it somewhere shorter — it must be outside /tmp `
      + `and outside the box's $HOME, which src/box-session.sh refuses.`);
  }
  // The sweep is pid-keyed and lives in `lift.mjs` — the root is now shared by every worktree on
  // the box, so removing everything that matches the prefix would delete a fixture another run is
  // writing into. See `freshFixture`, and SKEIN-590.
  const root = freshFixture(target, "ui-onboard");
  // The repo the person is going to register.
  //
  // **A remote, because that is the only kind skein takes.** This fixture used to hand the dialog a
  // local checkout — `skein add <path>` adopted one in place — and that capability is gone:
  // `repos::add_repo` refuses a path outright ("skein runs inside the fleet sandbox and cannot reach
  // a checkout on your machine, so a path-registered repo has nothing to fetch from"), and
  // `clone_mirror` no longer has a checkout to prefer over the remote. So the checkout below is not
  // what gets registered; it is what the remote is made FROM.
  const src = path.join(root, "my-project");
  fs.mkdirSync(src, { recursive: true });
  fs.writeFileSync(path.join(src, "README.md"), "# my project\n");
  const git = (...a) => spawnSync("git", ["-C", src, ...a], { stdio: "ignore" });
  git("init", "-q", "-b", "main");
  git("add", "-A");
  git("-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "init");

  // The bare repository `startGitHost` serves, and the reason this suite can reach the end at all:
  // `add_repo` clones the mirror INLINE before it registers anything, so a URL that does not really
  // answer fails the add rather than merely being unfetchable later. `update-server-info` is what
  // makes it clonable over plain static HTTP — git's "dumb" protocol — which is the whole of the
  // server in `startGitHost`. No git CGI, no daemon, nothing on `$PATH` beyond git itself.
  const bare = path.join(root, "my-project.git");
  spawnSync("git", ["clone", "-q", "--bare", src, bare], { stdio: "ignore" });
  spawnSync("git", ["-C", bare, "update-server-info"], { stdio: "ignore" });

  // `sbx`, as it behaves on the machine a first run actually happens on: the fleet sandbox is
  // already there, because that is what skein is running inside, and `exec` answers by running the
  // script here. That last part is what the real thing does from skein's point of view, and it is
  // why this fixture can go all the way to a created box.
  //
  // **The `fleet` marker is written up front** (SKEIN-627). It used to be absent, so that `sbx ls`
  // reported no sandboxes and the cockpit offered to make one; `create` is what wrote it. Nothing
  // in the flow writes it now, and nothing should — a `create` line appearing in `sbx.log` is a
  // failure this suite asserts against rather than a step it drives.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  const sbx = path.join(bin, "sbx");
  const state = path.join(root, "sbx-state");
  fs.mkdirSync(state);
  fs.writeFileSync(path.join(state, "fleet"), "");
  writeExecutable(sbx, `#!/bin/bash
printf '%s\\n' "$*" >> ${path.join(root, "sbx.log")}
case "$1" in
  ls)
    if [ -f ${state}/fleet ]; then
      echo '{"sandboxes":[{"name":"skein-fleet","status":"running","agent":"","workspaces":[]}]}'
    else
      echo '{"sandboxes":[]}'
    fi
    exit 0 ;;
  create)  touch ${state}/fleet; exit 0 ;;
  # The script is the LAST argument whatever the prefix, exactly as in smoke.mjs: skein addresses a
  # box through its placement, and there is no namespace here to enter.
  #
  # **With a HOME of its own.** The real \`sbx exec\` runs inside a sandbox, where HOME belongs to
  # that sandbox; here it runs on the machine the test is running on, so without this the scripts
  # skein sends into a box run against the REAL home of whoever is running the suite. That is not a
  # theoretical leak: provisioning links \$HOME/shared at the store it was given, so this suite
  # repointed the shared workspace of the box it ran in at a fixture under target/, and left it
  # dangling when the fixture was cleaned up. Every run did it again.
  exec)    exec env HOME=${path.join(root, "guest-home")} bash -c "\${@: -1}" ;;
  ports)   exit 0 ;;
esac
exit 0
`);
  // The home a script sent through `sbx exec` would see. In-fleet nothing takes that route — a box
  // is a namespace skein enters directly, so this stays empty and the provisioning check reads
  // `<fleet root>/<box>/home` instead. It is kept as the containment it always was: if anything
  // ever shells `sbx exec` again, it writes here rather than into the home of whoever ran the suite.
  fs.mkdirSync(path.join(root, "guest-home"));
  fs.mkdirSync(path.join(root, "home"));
  // The API token, written rather than read back: the server mints one at first use, and racing
  // that would make this flaky for a reason unrelated to onboarding. The auth path is still walked
  // end to end — the browser trades `?t=` for a cookie exactly as a person does.
  fs.writeFileSync(path.join(root, "home", "api-token"), API_TOKEN, { mode: 0o600 });
  return { root, src, bare, bin, sbx, state };
}

// The remote the person pastes into the dialog, served off the bare repo in the fixture.
//
// Static files and nothing else. Git's "dumb" HTTP protocol is exactly that: ask for `info/refs`,
// then for the loose objects and packs it names, all of which `update-server-info` has already
// written out. The clone `add_repo` runs is therefore real — a real `git clone --mirror` over a real
// socket — without a network, a git CGI, or a credential anywhere in it.
//
// Bound on 127.0.0.1:0 like everything else here, so two lanes cannot collide on a port.
function startGitHost(fx) {
  const server = http.createServer((req, res) => {
    // Only ever below the bare repo. `path.join` on a `..` would climb out of it, and a fixture
    // that serves the filesystem is a fixture nobody should run.
    const rel = decodeURIComponent(req.url.split("?")[0]).replace(/^\/my-project\.git/, "");
    const file = path.resolve(fx.bare, "." + rel);
    if (!file.startsWith(path.resolve(fx.bare) + path.sep)) { res.writeHead(403); return res.end(); }
    fs.readFile(file, (err, body) => {
      if (err) { res.writeHead(404); return res.end(); }
      res.writeHead(200, { "content-type": "application/octet-stream", "content-length": body.length });
      res.end(body);
    });
  });
  return new Promise(res => {
    server.listen(0, "127.0.0.1", () =>
      res({ server, url: `http://127.0.0.1:${server.address().port}/my-project.git` }));
  });
}

// A stand-in for the host warden, because skein no longer runs `sbx create` itself.
//
// It is on the checklist a first run reads, and it gates: health asks it for a sighting, and a
// checklist that says "ready" with no warden answering is the thing that sends somebody into a 500.
// So this fixture runs one, and `the checklist counts the warden` asserts what it makes the page
// say.
//
// **`/v1/create` is here to be asserted against, not driven** (SKEIN-627). No cockpit surface asks
// for a fleet any more, and `ensure_fleet` stopped creating one as a side effect of a box start —
// so this handler exists so that "launching a box creates no fleet" can check the route as well as
// the result. Without it the warden would refuse a create for the wrong reason, and the check would
// pass on a fixture that could not have failed.
//
// It runs the fake `sbx` rather than pretending, because that is the shape of the real one: it is
// the warden's process that runs the command, which is the whole reason the environment travels
// with the request.
function startWarden(fx) {
  const seen = [];
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", d => { body += d; });
    req.on("end", () => {
      seen.push(`${req.method} ${req.url}`);
      const send = o => {
        const text = JSON.stringify(o);
        res.writeHead(200, { "content-type": "application/json", "content-length": Buffer.byteLength(text) });
        res.end(text);
      };
      if (req.url.startsWith("/v1/fleet")) {
        return send({
          sandboxes: fs.existsSync(path.join(fx.state, "fleet")) ? ["skein-fleet"] : [],
          capabilities: ["create", "destroy"],
        });
      }
      if (req.url.startsWith("/v1/create")) {
        const argv = (JSON.parse(body || "{}").args) || [];
        // No approval prompt: there is nobody at a terminal in a test, and what this fixture is
        // for is the flow AROUND the decision. That a person is asked at all is asserted in the
        // warden's own crate, where it can be asserted without a browser.
        try { execFileSync(fx.sbx, argv, { stdio: "ignore" }); } catch {}
        return send({ state: "ran", ok: true, said: "made" });
      }
      if (req.url.startsWith("/v1/destroy")) {
        try { fs.rmSync(path.join(fx.state, "fleet")); } catch {}
        return send({ state: "ran", ok: true, said: "gone" });
      }
      send({ state: "ran", ok: true, said: "" });
    });
  });
  return new Promise(res => {
    server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port, seen }));
  });
}

// `whole`: this suite exists to show what a first run actually SAYS, and the evidence is usually
// the part of a failure after the colon — so a message is printed entire, not clipped to line one.
const { check, results, report } = ledger({ whole: true });
// Bound to the page below, once it exists.
let page, mustSee, settle;

// ---------- run ----------
const fx = makeFixture();
const door = await openDoor();
const port = door.port;
const warden = await startWarden(fx);
const githost = await startGitHost(fx);
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: path.join(fx.root, "home"),
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    // Where the warden is. Without this skein looks at the default 127.0.0.1:7879 — which on the
    // machine running these tests is either nothing or, worse, somebody's real warden.
    SKEIN_WARDEN: `127.0.0.1:${warden.port}`,
    PATH: `${fx.bin}:${process.env.PATH}`,
    // Deliberately NOT set: SKEIN_REGISTRY. A new machine has no `sandboxes.json`, and the
    // fallback hunts for a sibling `skein-shared/` named after another project entirely — the
    // exact state in which a first run used to declare itself broken.
    SKEIN_REGISTRY: "",
    SKEIN_SHARED: "",
    // The clone below goes to `githost`, on loopback. Anyone working inside a box has an
    // `http_proxy` pointing at the sandbox's egress proxy, and git honours it — so without this the
    // fixture's own remote is fetched via somebody's proxy, which either fails or, worse, does not.
    // Belt and braces with the `no_proxy` a box already sets, because CI sets neither.
    NO_PROXY: "127.0.0.1,localhost,::1",
    no_proxy: "127.0.0.1,localhost,::1",
    // A terminal tmux will not draw on, pinned, because that is what the server has wherever nobody
    // started it from a terminal — a CI runner, a service manager — and the box terminal is xterm.js
    // in the page whatever the server was started from (SKEIN-1310). Inherited, the run only ever
    // tested whichever TERM the person running it happened to have, which was always a good one.
    TERM: "dumb",
  },
});
const browser = await chromium.launch();
page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
mustSee = seeing(page);
settle = settler(page, 800);
page.setDefaultTimeout(5000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
page.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });

// What the runner's own shared workspace pointed at before any of this ran, so the check at the end
// has something to compare against. Read here rather than there: by then the fixture has been driven
// through box creation, which is the thing that used to move it.
const OWN_SHARED = (() => {
  try { return fs.readlinkSync(path.join(process.env.HOME || "", "shared")); } catch { return null; }
})();

console.log("\nfirst run");
await page.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await settle(1500);

await check("a machine with nothing on it shows the first-run checklist", async () => {
  const list = await mustSee("#fleet .empty", "the first-run checklist");
  const body = (await list.textContent()).toLowerCase();
  if (!body.includes("repositor")) throw new Error(`the checklist never mentions adding a repo: ${body.slice(0, 200)}`);
});

// **The warden is on the checklist, as information** (SKEIN-1184).
//
// It used to gate "ready", on the reasoning that a first Launch created the fleet through it. A
// Launch creates no fleet (SKEIN-627), and the owner's decision makes the warden optional
// (docs/decisions/warden-or-prompt.md): without one skein shows the person the command. So the step
// says which route this fleet is on — here, a warden answering — and is counted in nothing.
await check("the checklist says the warden is answering, as information rather than a step", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  if (h.warden?.level !== "satisfied")
    throw new Error(`this fixture runs a warden and health disagrees: ${JSON.stringify(h.warden)}`);
  const row = await mustSee("#fleet .fr-step.fr-info", "the checklist's warden line");
  const said = ((await row.textContent()) || "").toLowerCase();
  if (!said.includes("warden") || !said.includes("answering"))
    throw new Error(`the warden line does not say this fleet's warden is answering: ${said.slice(0, 300)}`);
  if (/start the warden|cargo build/.test(said))
    throw new Error(`the checklist still asks for a warden, or sends somebody to a compiler: ${said.slice(0, 300)}`);
});

// **And without one, a first run is still ready** — the checklist half of "a missing warden neither
// blocks ready nor turns the banner red"; the banner half is `a_missing_warden_does_not_turn_the_banner_red`
// in src/health/report.rs. The real `firstRunHtml`, handed the report this server gives for a warden
// nobody started, with every other step done. `repos` and `lastHealth` are put back after, since the
// rest of this suite reads them.
//
// Fails on: putting the warden back into `steps` with `done: h.warden?.level === "satisfied"` and a
// report where it is unsatisfied — the head then reads "one thing and you are running".
await check("a fleet with no warden reads ready on the checklist", async () => {
  const head = await page.evaluate(() => {
    const was = { lastHealth, repos };
    try {
      lastHealth = { ...lastHealth, sbx: { level: "satisfied", detail: "" }, logins: ["claude"],
        git_credential: "a GitHub App",
        // What `warden_health` says for a warden that is not there, and the one state that is still
        // a fault — something else on its port — which must not gate either.
        warden: { level: "unsatisfied", detail: "something is answering on that port", fix: "check it" } };
      repos = [{ id: "example" }];
      const div = document.createElement("div");
      div.innerHTML = firstRunHtml();
      return div.querySelector(".fr-head")?.textContent || "";
    } finally { ({ lastHealth, repos } = was); }
  });
  if (!/^ready/.test(head)) throw new Error(`with every step done and no usable warden the checklist reads "${head}"`);
});

// **Signing in is one click in the cockpit, from the checklist and from the board** (SKEIN-1183).
//
// Both used to say "run `skein login claude`", the board's chip "on the host" — where there is no
// skein. They open the same login terminal the expired-login banner opens now. The socket is
// captured rather than opened: what is asserted is that the page opens the login terminal onto the
// login route, and a real one would start an interactive agent login on the machine running this.
//
// Fails on: the checklist's `sign in to …` link or the chip's click going anywhere but
// `openLoginTerminal` — the terminal stays shut and no socket is asked for.
const captureLoginSocket = () => page.evaluate(() => {
  window.__realWS = window.__realWS || window.WebSocket;
  window.__asked = [];
  window.WebSocket = class {
    constructor(url) { window.__asked.push(url); this.readyState = 0; }
    send() {} close() { this.readyState = 3; this.onclose?.(); }
  };
});
const releaseLoginSocket = () => page.evaluate(() => {
  closeLoginTerminal();
  window.WebSocket = window.__realWS;
});
await check("the checklist's sign-in step opens the login terminal", async () => {
  const link = await mustSee("#fleet .fr-login", "the checklist's sign-in link");
  await captureLoginSocket();
  try {
    await link.click();
    const got = await page.evaluate(() => ({
      open: document.getElementById("loginterm").classList.contains("open"),
      asked: window.__asked.slice(),
    }));
    if (!got.open) throw new Error("clicking the checklist's sign-in step opened no login terminal");
    if (got.asked.length !== 1 || !/\/api\/login\/[a-z]+\/terminal$/.test(got.asked[0]))
      throw new Error(`the login terminal asked for ${JSON.stringify(got.asked)}, not the login route`);
  } finally { await releaseLoginSocket(); }
  const said = (await (await mustSee("#fleet .empty", "the first-run checklist")).textContent()) || "";
  if (/on the host|skein login/.test(said))
    throw new Error(`the checklist still tells a first run to run a command: ${said.slice(0, 300)}`);
});
await check("the board's sign in chip opens the same login terminal", async () => {
  await captureLoginSocket();
  try {
    const got = await page.evaluate(() => {
      // A box the board sees signed out, drawn by the real `render` and clicked the way a person
      // would. The next snapshot takes it away again.
      render([{ name: "example-main", repo: "example", state: "needs-input", blocked_kind: "auth", agent: "claude" }]);
      const chip = document.querySelector('#fleet [data-name="example-main"] .pchip');
      const shown = chip ? { text: chip.textContent, tip: chip.title } : null;
      chip?.click();
      return { shown, open: document.getElementById("loginterm").classList.contains("open"),
               asked: window.__asked.slice() };
    });
    if (!got.shown || got.shown.text !== "sign in") throw new Error(`no sign in chip was drawn: ${JSON.stringify(got.shown)}`);
    if (/on the host|skein login/.test(got.shown.tip)) throw new Error(`the chip still says to run a command: ${got.shown.tip}`);
    if (!got.open) throw new Error("clicking the sign in chip opened no login terminal");
    if (got.asked.length !== 1 || !/\/api\/login\/claude\/terminal$/.test(got.asked[0]))
      throw new Error(`the chip's terminal asked for ${JSON.stringify(got.asked)}, not claude's login route`);
  } finally { await releaseLoginSocket(); }
});

// The checklist's own claim about the fleet. `sbx` here answers, so this step must read as done —
// it is the one step a new person cannot fix from inside the cockpit, so a false negative sends
// them installing something they already have.
await check("it says sbx is answering, because it is", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  // `satisfied` specifically, not "not a fault": `unknown` here would mean sbx did not answer,
  // and the point of this step is that it did.
  if (h.sbx?.level !== "satisfied") throw new Error(`health says sbx is unusable on a machine where it answers: ${JSON.stringify(h.sbx)}`);
});

// A first run has no `sandboxes.json` and no `$SKEIN_REGISTRY`. That is not a fault, and reporting
// it as one used to be the first thing anyone saw.
await check("an absent legacy registry is not reported as a fault", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  if (h.registry?.level === "unsatisfied")
    throw new Error(`a fresh install is told its registry is broken: ${h.registry.detail}`);
});

// "How do you even create a box without a repo?" — you could, by pressing Enter. The Launch button
// was disabled with no repos registered, and the branch field's Enter handler called `launchBox`
// directly, so the gate was on the one way in that a person about to type a branch name is least
// likely to use. The name then fell back to the literal "box", and `box-my-feature` belongs to no
// registered repo — refused by the launcher, after the dialog had closed and a dock tab had opened
// onto the refusal.
await check("with no repository, launching is refused rather than half-done", async () => {
  await page.evaluate(() => openNewBox());
  await settle(600);
  const disabled = await page.$eval("#nb-go", el => el.disabled);
  if (!disabled) throw new Error("the Launch button is live with nothing to launch into");
  await page.fill("#nb-branch", "my-feature");
  await page.press("#nb-branch", "Enter");
  await settle(1200);
  // Asserted on what the *cockpit* did, not on what reached the board: a box that fails to start
  // never appears on the board either, so "no such box" is true of the bug as well as the fix. What
  // separates them is that the buggy path closes the dialog, opens a dock tab and puts a terminal
  // on screen — a launch, all the way up to the refusal it was always going to hit.
  const opened = await page.evaluate(() => [...sessions.keys()]);
  if (opened.length) throw new Error(`Enter opened a terminal for ${opened.join(", ")} with no repo to launch into`);
  const stillOpen = await page.evaluate(() => newbox.classList.contains("open"));
  if (!stillOpen) throw new Error("the dialog closed as if the launch had been accepted");
  await page.evaluate(() => closeNewBox());
  await settle(300);
});

console.log("\nadding the first repo");
// **The dialog must not offer what the server refuses** (SKEIN-588). `repos::add_repo` takes a
// remote and nothing else — `registrable_source` (src/repos/source.rs) accepts https/http/ssh/git@
// — while the label, the placeholder and the footer hint here all offered a local path as an equal
// option, and the footer promised to "adopt" one in place, which is machinery that went with
// in-fleet skein (SKEIN-465). Following the dialog's own instructions produced a red box.
//
// It reads the three strings a person reads BEFORE typing, and requires each to be non-empty. That
// is the half that makes this able to fail for the right reason: with a selector wrong every string
// is "", and a check that only forbade words would pass loudest on a dialog that never rendered.
await check("the add-repo dialog offers a remote and only a remote", async () => {
  await page.evaluate(() => openAddRepo());
  await settle(400);
  await mustSee("#addrepo .nb-foot .hint", "the add-repo footer hint");
  const copy = await page.evaluate(() => ({
    label: (document.querySelector("#addrepo label.nb-lbl") || {}).textContent || "",
    placeholder: (document.getElementById("ar-src") || {}).placeholder || "",
    "footer hint": (document.querySelector("#addrepo .nb-foot .hint") || {}).textContent || "",
  }));
  for (const [where, text] of Object.entries(copy)) {
    if (!text.trim()) throw new Error(`the add-repo ${where} is empty — this check read nothing`);
    const offered = text.match(/local path|path on this machine|adopts?\b|~\/code|\/home\/you/i);
    if (offered) throw new Error(`the add-repo ${where} still offers a path ("${offered[0]}"): "${text.trim()}"`);
  }
  // And it says what it does take, rather than only not saying the wrong thing.
  if (!/url/i.test(copy.label))
    throw new Error(`the field never names what it takes: "${copy.label.trim()}"`);
  // The empty-field refusal is the fourth sentence that used to ask for a path, and it is the one a
  // person meets by pressing the button. Driven, not read: it is written by `submitAddRepo`.
  await page.fill("#ar-src", "");
  await page.click("#ar-go");
  await settle(200);
  const said = (await page.textContent("#ar-msg")) || "";
  if (!said.trim()) throw new Error("pressing Add on an empty field said nothing at all");
  if (/path/i.test(said)) throw new Error(`the empty-field message still asks for a path: "${said.trim()}"`);
});

// **A green "found: folder" is the same offer in a different grammar** (SKEIN-806). The copy above
// stopped inviting a path; this is the field's own answer, and it used to affirm one — type
// `~/code/thing`, read `found: folder` in green, press Add, get `add_repo`'s refusal. Narrowing the
// label while keeping the affirmation would have moved SKEIN-588's dead end one step later rather
// than closing it, so the source field is no longer wired to the path probe at all.
//
// **The control used to be the store field, and SKEIN-535 deleted it.** That field was the other
// half of this dialog wired to the probe, so the SAME path went through it first and this refused
// to judge the source field until it had seen the machinery answer for that exact directory. The
// route refuses `store` outright now and the field is gone, which takes the control with it — and
// the reason the control existed has not gone anywhere: a probe removed on purpose and a probe
// broken by a renamed id leave the source field equally silent, and nothing in an empty string
// says which.
//
// So the control is rebuilt out of the two things it was actually standing in for, which is
// stronger than the field was because neither half depends on a second field continuing to exist:
//
//   * `/api/path` is asked directly, and must be GONE (SKEIN-947). The owner removed it with the
//     SSH key field, its last caller, so a silent source field is now the only thing it can be. If
//     the route came back, a probe could be wired to this field again and an empty note would no
//     longer prove it was not. So this refuses to judge the field while the route answers.
//   * `#ar-src-note` is required to EXIST before its emptiness is read. Renaming that id is the
//     exact way this check would go quietly vacuous, and `textContent` of a missing element is the
//     same empty string as a silent field.
await check("the add-repo source field does not probe a typed path", async () => {
  const folder = path.join(fx.root, "home");
  // The control: the endpoint a probe would call, asked for the very directory typed below.
  const probe = await fetch(
    `http://127.0.0.1:${port}/api/path?p=${encodeURIComponent(folder)}`,
    { headers: authHeader() });
  if (probe.status !== 404)
    throw new Error(`/api/path answers again (HTTP ${probe.status}), so a path probe could be \
wired to this field and an empty note would not show it is not`);
  await page.evaluate(() => openAddRepo());
  await settle(400);
  // The note element must be there to be empty. Without this, a renamed id passes forever.
  if (!(await page.$("#ar-src-note")))
    throw new Error("#ar-src-note is gone, so this check was reading the empty string off nothing");
  // Long enough for a debounce and a round trip, if a probe were ever wired here again.
  await page.fill("#ar-src", folder);
  await settle(900);
  const src = (await page.textContent("#ar-src-note")) || "";
  if (src.trim())
    throw new Error(`the repo-source field still answers for a path: "${src.trim()}"`);
});

// **The dialog no longer offers a shared-data folder at all** (SKEIN-535). It took an absolute host
// path and sent it as `store`, and the server scaffolded a `.claude` tree wherever it pointed. The
// route refuses `store` now, so the field would be the SKEIN-588/806 shape one field along: the
// dialog offering what the server refuses. Asserted on the id AND on the disclosure's own heading,
// because deleting the input and leaving the label is how half a removal reads as a whole one.
//
// **And it must still say where the capability went.** Adopting an existing store is CLI-only now,
// which is a decision rather than a loss — but the field was the only place a person could learn
// that it is possible at all, and a capability withdrawn in silence reads as one that is gone. The
// 400 names `skein add --store` too, and reaches only somebody who already found a way to send
// `store`; this is what the person who came looking for the field reads instead.
//
// So the forbidden thing here is the FIELD, not the words: the copy is now expected to talk about
// adopting a store, and an earlier draft of this check banned that phrase outright — which would
// have failed the moment the dialog started doing the right thing.
await check("the add-repo dialog offers no shared-data folder, and says where it went", async () => {
  await page.evaluate(() => openAddRepo());
  await settle(400);
  if (await page.$("#ar-store"))
    throw new Error("the shared-data folder field is back; POST /api/repos refuses `store` (SKEIN-535)");
  const dialog = (await page.textContent("#addrepo")) || "";
  if (!dialog.trim())
    throw new Error("the add-repo dialog read as empty — this check read nothing");
  if (/Advanced — shared data folder/i.test(dialog))
    throw new Error("the Advanced shared-data-folder disclosure is back, and the route refuses `store`");
  if (!/--store/.test(dialog))
    throw new Error(`the dialog withdrew the shared-data folder without saying where it went, so a \
person who used that field has no way to find \`skein add --store\`: "${dialog.trim().slice(0, 240)}"`);
});

// **This check used to paste a local path, and it was measuring nothing.**
//
// Adopting a checkout was removed with local-path repos, so the POST was refused every time — and
// the refusal's own advice ("`git -C <path> remote get-url origin` prints it") contains the word
// `origin`, which is the only thing the assertion below it looked for. So a hard error read as the
// expected soft warning, the suite walked on, and the ten checks after it failed on a repo that had
// never been registered. A test can be wrong in the direction of passing, and this one was.
//
// What a new person actually does now is paste a URL, so that is what this drives.
await check("the add-repo dialog takes a git URL", async () => {
  await page.evaluate(() => openAddRepo());
  await settle(400);
  await mustSee("#addrepo.open, #addrepo", "the add-repo dialog");
  await page.fill("#ar-src", githost.url);
  await settle(200);
  // Named before it is created, off the URL alone: the box names a person is about to live with are
  // on screen before they commit to anything.
  const derived = (await page.textContent("#ar-derived")) || "";
  if (!derived.includes("my-project"))
    throw new Error(`the dialog never says what the boxes will be called: "${derived.trim()}"`);
  // The fixture's git host is on loopback, so it is not GitHub — and the dialog says what that costs
  // before the clone rather than after it, in the owner's approved words (SKEIN-812). Nothing is
  // sent until the second press.
  await page.click("#ar-go");
  await settle(200);
  const host = new URL(githost.url).hostname;
  const warned = (await page.textContent("#ar-msg")) || "";
  const want = `${host} is not GitHub: boxes of this repo can commit but not push, and it has no review queue. Add it anyway?`;
  if (warned !== want) throw new Error(`the first press did not ask about a non-GitHub host: "${warned}"`);
  const early = await (await fetch(`http://127.0.0.1:${port}/api/repos`, { headers: authHeader() })).json();
  if (early.length) throw new Error("the warning was shown after the repo had already been added");
  await page.click("#ar-go");
  // The clone is real, and `add_repo` runs it inline before it registers anything.
  await settle(4000);
  const note = (await page.textContent("#ar-msg")) || "";
  // A clean add says nothing and closes itself; anything left in the message box is the failure,
  // and printing it is the difference between a diagnosis and "it did not work".
  if (await page.evaluate(() => arModal().classList.contains("open")))
    throw new Error(`the add-repo dialog would not close after it was done: "${note.trim()}"`);
});

await check("the repo is registered", async () => {
  const repos = await (await fetch(`http://127.0.0.1:${port}/api/repos`, { headers: authHeader() })).json();
  if (!repos.length) throw new Error("adding a repo through the UI registered nothing");
  if (repos[0].id !== "my-project") throw new Error(`unexpected repo id ${repos[0].id}`);
});

console.log("\nlaunching the first box");
await check("the new-box dialog opens with the repo selected", async () => {
  await page.evaluate(() => openNewBox());
  await settle(1200);
  await mustSee("#newbox.open", "the new-box dialog");
  const id = await page.evaluate(() => currentRepoId());
  if (id !== "my-project") throw new Error(`the dialog would name the box after "${id}"`);
});

await check("the repo is on screen even though there is only one", async () => {
  const el = await mustSee("#nb-repo", "the repo select");
  const value = await el.inputValue();
  if (value !== "my-project") throw new Error(`the visible repo is ${value}`);
});

await check("the footer names the box that will be created, not a placeholder", async () => {
  await page.fill("#nb-branch", "main");
  await settle(300);
  const hint = (await page.textContent("#newbox .nb-foot .hint")) || "";
  if (!hint.includes("my-project-main"))
    throw new Error(`the hint never names the box: "${hint.trim()}"`);
});

// **The fleet is already there, and the launch takes it as it finds it** (SKEIN-627).
//
// This click used to be interrupted. `/api/fleet/plan` carried an `exists` tri-state, the page
// opened a create-fleet dialog on `exists === false`, and the person sized the sandbox before the
// box they had asked for was allowed to start. Both ends are deleted: skein runs inside the
// sandbox, so `fleet::fleet_exists` answers `Some(true)` about the fleet it is standing in and
// `None` about any other — `Some(false)` never arises, the dialog could never open, and a gate
// nobody can pass is a gate that stops every launch dead.
//
// So the property is the absence of the interruption, asserted the way the no-repo check above
// asserts its presence: a session opens, and the dialog that asked for the branch closes behind it.
await check("the first launch is not interrupted to ask about the fleet", async () => {
  await page.evaluate(() => launchBox("main"));
  await settle(1500);
  const modal = await page.evaluate(() =>
    [...document.querySelectorAll("[aria-hidden].open")].map(el => el.id));
  if (modal.length)
    throw new Error(`the launch stopped on a dialog: ${modal.join(", ")}`);
  const opened = await page.evaluate(() => [...sessions.keys()]);
  if (!opened.includes("my-project-main"))
    throw new Error(`Launch opened nothing — the flow is gated on something: ${JSON.stringify(opened)}`);
});

await check("launching does not refuse the box it just named", async () => {
  await settle(4000);
  // Whatever else happens, the one answer that means the flow is broken at the naming step is the
  // launcher refusing the name the dialog itself composed.
  const term = await page.evaluate(() => {
    const rows = document.querySelector(".xterm-rows");
    return rows ? rows.innerText : "";
  });
  const hit = term.split("\n").find(l => /belongs to no registered repo/.test(l));
  if (hit) throw new Error(`the cockpit named a box its own launcher will not accept:\n${hit.slice(0, 300)}`);
});

// **Nothing about starting a box creates a fleet, by any route** (SKEIN-576, SKEIN-627).
//
// This check used to assert the create happened and that the warden was the one who did it. The
// create is gone from this path entirely — `ensure_fleet` stopped creating, and the cockpit surface
// that asked for one is deleted — so what is left to protect is the half that always mattered:
// **skein must never run `sbx create` itself.** A fallback that did would be the one taken on
// exactly the day something was wrong, and creating a fleet is a privileged, minutes-long,
// machine-shaped act that must not happen because somebody launched a box.
//
// Both routes are checked, because either alone can be true for the wrong reason: no `sbx create`
// on this machine, and nothing asked of the warden either — the fixture's warden runs the fake
// `sbx`, so a create driven through it would leave `sbx.log` looking innocent.
await check("launching a box creates no fleet — not by skein, not through the warden", async () => {
  // No log at all is the ordinary answer: a box in this fleet is a namespace skein enters directly,
  // so a whole first run can go by without `sbx` being invoked once. It is still read rather than
  // assumed, because the warden below runs the fake `sbx` — a create driven through it writes this
  // file, and that is the route the second half of this check would otherwise take on trust.
  const log = path.join(fx.root, "sbx.log");
  const calls = fs.existsSync(log) ? fs.readFileSync(log, "utf8") : "";
  const create = calls.split("\n").find(l => l.startsWith("create "));
  if (create)
    throw new Error(`starting a box ran \`sbx create\`, which is the side effect SKEIN-576 removed: ${create}`);
  const asked = warden.seen.filter(call => call.includes("/v1/create"));
  if (asked.length)
    throw new Error(`starting a box asked the warden to create a fleet: ${JSON.stringify(asked)}`);
});

// **It waits on the start's own answer, not on twenty seconds** (SKEIN-1272). The start ends one of
// two ways, and each says so: the box is listed, or `skein start` records why it failed in
// `starts/<box>.err` (`fleet::start::remember_start_failure`), which is the only other way out. So
// this polls for either and stops at the first — a failure is reported the moment it is recorded,
// rather than waited out. The bound is SKEIN-657's 60 seconds, the one the provisioning check below
// already uses, and it is there only so a start that answers neither way fails with this sentence
// instead of hanging. The flat twenty it replaces failed three CI runs on a box that had started:
// in run 39863157406 this check said "the first box never appeared" and the check after it, which
// waits, found that same box provisioned.
await check("and the box ends up on the board", async () => {
  const starts = path.join(fx.root, "home", "starts", "my-project-main.err");
  const t0 = Date.now();
  let polls = 0;
  for (const deadline = t0 + 60_000; Date.now() < deadline && !fs.existsSync(starts); ) {
    const boxes = await (await fetch(`http://127.0.0.1:${port}/api/boxes`, { headers: authHeader() })).json();
    polls++;
    if (boxes.some(b => b.name === "my-project-main")) return;
    await settle(250);
  }
  const waited = `${polls} polls over ${Date.now() - t0}ms`;
  const why = fs.existsSync(starts) ? fs.readFileSync(starts, "utf8") : "(nothing recorded)";
  // What the create terminal itself said. The whole reason this suite exists is that the CLI is not
  // where onboarding happens, so the terminal's own text is the evidence, not a re-run by hand.
  // **From xterm's buffer, not from the DOM** (SKEIN-1310): the cockpit keeps xterm's canvas
  // renderer, so `.xterm-rows` is not a reliable copy of what was said. It came back empty in both
  // jobs of run 39905176082; the buffer, read in run 39907282050's copy of the same failure, held
  // the whole start and then tmux's refusal.
  const pane = await page.evaluate(() => {
    const s = sessions.get("my-project-main");
    if (!s) return "(no terminal session for my-project-main)";
    const buf = s.term.buffer.active;
    const lines = [];
    for (let i = 0; i < buf.length; i++) {
      const l = buf.getLine(i)?.translateToString(true) || "";
      if (l.trim()) lines.push(l);
    }
    return `${lines.slice(-30).join("\n")}\n(socket readyState ${s.ws.readyState})`;
  });
  // Whether the start placed the box, and whether the server lists it now. A record here with the
  // box absent from the board is a different failure from a start that never got that far.
  const places = path.join(fx.root, "home", "places");
  const placed = fs.existsSync(places)
    ? fs.readdirSync(places).map(f => `${f}: ${fs.readFileSync(path.join(places, f), "utf8").replace(/\s+/g, " ").slice(0, 160)}`).join("\n") || "(empty)"
    : "(no places directory)";
  const now = await (await fetch(`http://127.0.0.1:${port}/api/boxes`, { headers: authHeader() })).json();
  // Defensively: `sbx` is not invoked at all on a normal in-fleet run, so this file often does not
  // exist — and a failure message that throws ENOENT reading its own evidence reports nothing about
  // the failure it was called for. That is exactly what happened while this suite was being
  // retargeted (SKEIN-627): the box genuinely never appeared and all anyone saw was the missing log.
  const log = path.join(fx.root, "sbx.log");
  const calls = fs.existsSync(log)
    ? fs.readFileSync(log, "utf8").split("\n").slice(-10).join("\n")
    : "(sbx was never invoked, which is normal in-fleet)";
  throw new Error(`the first box never appeared (${waited}).\n--- terminal ---\n${pane}\n--- recorded ---\n${why}\n--- placed ---\n${placed}\n--- listed now ---\n${JSON.stringify(now.map(b => b.name))}\n--- last sbx calls ---\n${calls}`);
});

// The box's place record, waited for. **Listed is not placed**: the board lists a box from the
// moment its start is recorded (`starts/<box>.starting`, which shows a start in progress), and the
// place record is written later in that start. The two checks below read the record, and read
// straight after the board listed the box they found nothing there under load (gates run f0562589,
// ENOENT on places/my-project-main.json). Bounded by the same 60 seconds as the check above, and a
// recorded start failure ends the wait with its own words.
async function placeRecord() {
  const rec = path.join(fx.root, "home", "places", "my-project-main.json");
  const starts = path.join(fx.root, "home", "starts", "my-project-main.err");
  for (const deadline = Date.now() + 60_000; Date.now() < deadline; ) {
    if (fs.existsSync(rec)) {
      try { return JSON.parse(fs.readFileSync(rec, "utf8")); } catch { /* mid-write: read again */ }
    }
    if (fs.existsSync(starts))
      throw new Error(`the box was never placed; its start recorded:\n${fs.readFileSync(starts, "utf8")}`);
    await settle(250);
  }
  throw new Error("the box was listed but never placed: no places/my-project-main.json within 60s");
}

// **The create terminal ends attached to the box's agent session, as a tmux client of it**
// (SKEIN-1310). The launch is `skein start <box> --attach`, and the attach is a `tmux
// attach-session` drawing on the pane in the page. It used to inherit the server's own `TERM`, and
// where the server has none worth the name tmux refused — "open terminal failed: terminal does not
// support clear" — so the box started, the terminal closed, and `skein start` recorded `env exited
// non-zero` as why its start had failed. That record is also what the check above stops on, so
// master went red whenever the refusal landed before a poll saw the box listed.
//
// Asked of tmux rather than read off the page: a client on the box's own socket is the attach
// having happened, and the terminal it names is the one the server handed it. The suite pins the
// server's `TERM` to `dumb` above, so an inherited one fails here on every machine and not only in CI.
await check("the create terminal attaches to the box's session, whatever TERM the server has", async () => {
  const rec = await placeRecord();
  const starts = path.join(fx.root, "home", "starts", "my-project-main.err");
  const said = () => page.evaluate(() => {
    const s = sessions.get("my-project-main");
    if (!s) return "";
    const buf = s.term.buffer.active, lines = [];
    for (let i = 0; i < buf.length; i++) {
      const l = buf.getLine(i)?.translateToString(true) || "";
      if (l.trim()) lines.push(l);
    }
    return lines.slice(-20).join("\n");
  });
  for (const deadline = Date.now() + 60_000; Date.now() < deadline; ) {
    const out = spawnSync("tmux", ["-S", rec.sock, "list-clients", "-F", "#{client_termname}"], { encoding: "utf8" });
    const clients = (out.stdout || "").split("\n").filter(Boolean);
    if (clients.length) {
      if (!clients.includes("xterm-256color"))
        throw new Error(`the box's session has a client, but on terminal ${JSON.stringify(clients)}, not the page's xterm-256color`);
      return;
    }
    const pane = await said();
    if (/open terminal failed/.test(pane) || fs.existsSync(starts))
      throw new Error(`the create terminal never attached to the box it started.\n--- recorded ---\n${
        fs.existsSync(starts) ? fs.readFileSync(starts, "utf8") : "(nothing recorded)"}\n--- terminal ---\n${pane}`);
    await settle(500);
  }
  throw new Error(`no client attached to ${rec.sock} within 60s.\n--- terminal ---\n${await said()}`);
});

// **The box's agent is the fixture's stand-in, on every machine** (SKEIN-1312). A box runs the
// first `claude` on its own PATH, which puts the launcher's `~/.local/bin` ahead of
// `/usr/local/share/npm-global/bin`; on a dev box the second holds the real CLI, and this suite's box
// started it — its first-run screen on the page — while on a runner with none the session fell back
// to a shell. `harness/server.mjs` now puts a stand-in in the server's `~/.local/bin`, and this asks
// the box's own tmux what its agent pane printed. **What makes it fail:** the stand-in not written
// (`fixtureHome`), on any machine — on one with a real CLI the pane shows that CLI instead, and on
// one without, the "not installed" line.
await check("the box's agent session runs the fixture's stand-in, not whatever agent CLI this machine has", async () => {
  const rec = await placeRecord();
  const panes = () => {
    const ids = spawnSync("tmux", ["-S", rec.sock, "list-panes", "-a", "-F", "#{pane_id}"], { encoding: "utf8" });
    return (ids.stdout || "").split("\n").filter(Boolean).map(id =>
      spawnSync("tmux", ["-S", rec.sock, "capture-pane", "-p", "-t", id], { encoding: "utf8" }).stdout || "").join("\n");
  };
  let seen = "";
  for (const deadline = Date.now() + 30_000; Date.now() < deadline; ) {
    seen = panes();
    if (seen.includes(`${FIXTURE_BOX_AGENT}: claude in this box`)) return;
    await settle(500);
  }
  throw new Error(`the box's agent pane never showed the stand-in. It shows:\n${seen.trim().split("\n").slice(-15).join("\n")}`);
});

// **The box's home is the one under the fleet root, not `guest-home`** (SKEIN-627).
//
// The property is unchanged and still worth its own check: box provisioning links `$HOME/shared` at
// the repo store it was given, so a run that gets `$HOME` wrong repoints the shared workspace of the
// box the SUITE is running in at a fixture under a temp root — and then deletes the fixture on the
// way out, leaving a dangling symlink. Every run did it again, and nothing said a word.
//
// What changed is where to look. This used to read `guest-home`, the `HOME` the fixture's fake
// `sbx exec` supplies, because skein reached into a box by shelling `sbx exec` and there was no
// sandbox on the test machine to enter. In-fleet a box is a namespace inside the sandbox skein is
// already in, so skein enters it directly: `sbx` is not invoked at all, `guest-home` stays empty,
// and the home provisioning actually writes is `<fleet root>/<box>/home`. Reading the old path
// asserted nothing about a flow that no longer passes through it.
//
// **It waits for the link, and that is not decoration** (SKEIN-657). The check above returns the
// moment the box is LISTED, which is not the moment it is provisioned: the kit, the hooks and this
// symlink are written inside the box afterwards, and skein says so on the way past — "provisioning
// my-project-main (kit, hooks, approved packages) — up to 15 minutes". The two used to look
// simultaneous because every box start first copied 466 MB out of the runner's home, which held the
// listing back long enough for provisioning to finish inside the gap. With that copy gone the box
// appears in a fraction of the time and the gap is real: this check failed one six-lane run in four
// with "nothing linked a shared workspace", on a box that had started perfectly well. So it waits
// on the artefact it is about rather than on a clock — which is what SKEIN-657 asks for in as many
// words, "the suite waits on the thing it actually needs rather than a wall-clock timeout". The
// bound exists only so a box that never provisions fails with this sentence instead of hanging.
await check("provisioning ran in the box's home, not in the home of whoever ran this", async () => {
  const boxHome = path.join(fx.root, "fleet", "my-project-main", "home", "shared");
  // `lstat` and not `existsSync`: a symlink whose target is missing does not "exist", and the point
  // of the wait is to stop as soon as provisioning has written the link — so that a link pointing
  // somewhere wrong is reported by the assertions below rather than waited out and reported as an
  // absence.
  const linked = () => { try { fs.lstatSync(boxHome); return true; } catch { return false; } };
  for (let i = 0; i < 240 && !linked(); i++) await new Promise(r => setTimeout(r, 250));
  if (!fs.existsSync(boxHome)) {
    throw new Error("nothing linked a shared workspace in the box's home — did provisioning run?");
  }
  const at = fs.readlinkSync(boxHome);
  if (!at.startsWith(fx.root)) {
    throw new Error(`the box's shared workspace points outside the fixture: ${at}`);
  }
  // And it is the repo's store it points at, not merely something inside the fixture: `shared` is
  // scoped to a REPO, so a link that lands anywhere else has crossed the boundary the store exists
  // to keep.
  if (!at.includes(path.join("repos", "my-project"))) {
    throw new Error(`the box's shared workspace is not this repo's store: ${at}`);
  }
  // And the runner's own is exactly as it was.
  let mine = null;
  try { mine = fs.readlinkSync(path.join(process.env.HOME || "", "shared")); } catch {}
  if (mine !== OWN_SHARED) {
    throw new Error(
      `this suite repointed the shared workspace of the box it ran in: ${OWN_SHARED} -> ${mine}`,
    );
  }
});

// **The box is seeded from this suite's home, and this suite's home is a fixture** (SKEIN-657).
//
// The same subject as the check above, from the other end. That one asks whether provisioning wrote
// into the box's home; this asks where that home was seeded FROM, which is a different question with
// a different failure. `src/box-session.sh` copied `$HOME/.claude` and five siblings into every box
// it started, and `$HOME` in a suite's server is whatever the harness put there. Unpinned it was the
// home of whoever ran the suite: 477.9 MB carrying that person's conversations and
// `.credentials.json`, measured by running this check against the unpinned harness — copied per
// box, out of a directory Claude Code renames files inside, under a `cp -a … || exit 1` that kills
// the launch when one vanishes mid-copy. That is what this suite kept reporting as "the first box
// never appeared", and it is the same `$HOME` SKEIN-681 is about: the one `box-session.sh` binds
// `~/.local` and `~/.cargo` read-WRITE out of.
//
// **Every clause here is about the state the LAUNCHER leaves, and none about what the box does
// afterwards** — which took a red run to get right, and is the whole trick of this check. A box
// runs a real agent, and that agent writes into its own private `~/.claude`: 631 KB of
// `cache/changelog.md`, a `plugins/marketplaces/…` git clone, a `.claude.json` beside it, growing
// for as long as provisioning runs. So "the seeded home is under 1 MB" and "there is no
// `.claude.json`" both looked like tells and are races — the first written this way failed a
// six-lane run at 0.7 MB with a `.claude.json` the box had made itself, while the same check had
// passed at 0.0 MB minutes earlier. What is asserted instead is what only a seed can put there:
//
//   * the sentinel in the box's `.profile`, which exists in no home but the one
//     `harness/server.mjs` builds. Positive evidence, and the only clause here that fails if the
//     box never starts at all.
//   * the same sentinel NOT in the box's `~/.claude` (SKEIN-1235). The launcher no longer copies
//     that directory at all: a new box gets the login and skein's defaults, and nothing else of
//     the home it was started from, so a copy of the fixture's `.claude` means the whole-directory
//     seed is back — and with it, from a real home, a privileged box's history and memory.
//   * `.credentials.json`, which arrives only from a home that has a login — a box does not log
//     itself in, and the fixture's home has none.
//   * an EMPTY `projects/`. It looks like the obvious tell and is subtler than it looks: the
//     directory exists in both arms, because `box-session.sh` binds the box's own conversation
//     record over `$HOME/.claude/projects` and bwrap makes the mountpoint. A bind changes what is
//     seen INSIDE the namespace, so everything the box writes lands in `<state>/claude-projects`
//     and this directory keeps whatever the seed put in it — nothing, or the runner's entire
//     conversation history. It is the size assertion, expressed as the thing the size was standing
//     in for.
await check("the box was seeded from this suite's fixture home, not from the runner's, and got none of its ~/.claude", () => {
  const boxHome = path.join(fx.root, "fleet", "my-project-main", "home");
  const seeded = path.join(boxHome, ".claude");
  const read = at => { try { return fs.readFileSync(at, "utf8"); } catch { return ""; } };
  const bytes = dir => fs.readdirSync(dir, { withFileTypes: true }).reduce((n, e) => {
    const at = path.join(dir, e.name);
    if (e.isDirectory()) return n + bytes(at);
    if (!e.isFile()) return n;
    try { return n + fs.statSync(at).size; } catch { return n; }
  }, 0);
  const entries = dir => { try { return fs.readdirSync(dir); } catch { return []; } };
  const there = fs.existsSync(seeded);
  const found = {
    theFixturesProfile: read(path.join(boxHome, ".profile")).includes(FIXTURE_HOME_SENTINEL),
    theFixturesClaudeHome: there && fs.existsSync(path.join(seeded, FIXTURE_HOME_SENTINEL)),
    theRunnersCredentials: there && fs.existsSync(path.join(seeded, ".credentials.json")),
    theRunnersConversations: entries(path.join(seeded, "projects")).length > 0,
  };
  const want = {
    theFixturesProfile: true,
    theFixturesClaudeHome: false,
    theRunnersCredentials: false,
    theRunnersConversations: false,
  };
  for (const key of Object.keys(want)) {
    if (found[key] !== want[key]) {
      const size = there ? `${(bytes(seeded) / 1e6).toFixed(1)} MB` : "(the box has no ~/.claude at all)";
      throw new Error(`the box's ~/.claude is ${size}: ${JSON.stringify(found)}`);
    }
  }
});

await check("no page errors and no 5xx along the way", async () => {
  if (noise.length) throw new Error(noise.slice(0, 5).join("\n"));
});

const failed = report({ log });
await browser.close();
warden.server.close();
githost.server.close();
// The boxes this run launched, before the directory holding their sockets goes.
//
// A box deliberately outlives the skein that started it — that is the whole point of the tmux
// session being the box — so killing the server does not end one, and deleting its socket does not
// either: tmux holds the open file, and the session sits there idle for ever with nothing left
// that could ever reach it. Cheap one at a time and invisible, which is how 126 of them
// accumulated on one machine beside the 105 spinning supervisors, counted there.
//
// Deliberately not `skein stop`: the server is already dead by here, and a box whose fleet is
// about to be deleted does not need an orderly stop, it needs to not exist. `kill-server` ends
// every process in the session, which is exactly what removing the directory assumes has happened.
for (const sock of fs.globSync(path.join(fx.root, "fleet", "*", "session.sock"))) {
  try { spawnSync("tmux", ["-S", sock, "kill-server"], { stdio: "ignore" }); } catch {}
}
const leftRunning = stopThenRemove([fx.root]);
process.exit(failed.length || leftRunning.length ? 1 : 0);
