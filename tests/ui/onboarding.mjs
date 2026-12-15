// A genuine first run, in the browser, with nothing on disk.
//
// Every other suite here starts from a fixture that has already been through onboarding: a repo in
// `repos.json`, a placement record, a box on the board. So the path a new person actually walks —
// open the cockpit, add a repo, launch the first box — was the one path no test had ever taken, and
// it is the one that broke. Reported as "it simply doesn't work when I launch box", after which
// driving the same flow from the CLI found nothing, because the CLI is not where it happens.
//
// So: no config.json, no repos.json, no registry — and a fake `sbx` that behaves the way a real one
// does on a machine that has never run skein. Then click through it, at /next (SKEIN-1732): the
// first-run walk opens, the add dialog (src/web/next/repo-add.js) adds a repo from a pasted URL and
// starts its first box with the same press, and the box's Agent terminal attaches to it. The box is
// made for real — `POST /api/boxes/<box>/create`, a real start, a real tmux — which is the half
// `next-firstrun.mjs` fakes; the walk's own steps are that suite's.
//
// What the current cockpit had and /next does not, so it is not checked here: the first box's name
// on screen before anything is pressed (the field says "chosen for you", and the name is asked of
// `/api/repos/<id>/box-name` after the clone), and the New box dialog with its repo picker (A2: the
// first box comes from the add dialog, later ones from the repo's page). Signing in from the walk
// is `next-firstrun.mjs`'s, and a signed-out box's sign-in is the Inbox's (`next-inbox.mjs`).
//
// **The fleet sandbox is the one thing that IS already there, and that is the correction**
// (SKEIN-627). This fixture used to start with `sbx ls` empty and drive the create-fleet dialog on
// the way to the first box, which described a skein that existed before its fleet did. It does not:
// `bootstrap.sh` runs inside the sandbox, so the sandbox is made first and skein is started in it.
// A first run meets a fleet that already exists and a cockpit with nothing to ask about it —
// `fleet::fleet_exists` can only answer `Some(true)` about the fleet this process is standing in.
// What that leaves to protect is the negative: **starting a box must not create or size a fleet**,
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
  fs.mkdirSync(path.join(root, "home", "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(root, "home", "private", "api-token"), API_TOKEN, { mode: 0o600 });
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

// Every request the page makes, so a check can say what was and was not sent.
const sent = [];
page.on("request", r => sent.push(`${r.method()} ${new URL(r.url()).pathname}`));

console.log("\nfirst run");
await page.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

// The walk's own steps — naming the machine, signing in, the identity, the App, and its repo and box
// steps — are `next-firstrun.mjs`'s, against a fixture whose volume is already owned. What is held
// here is that a machine with NOTHING on it, no config, no repos, no registry, reaches it at all.
//
// Fails on: `frAfterBoxes` not opening the walk, or `/api/boxes` failing on a machine with no
// registry, so the boxes are never read and the walk never opens.
await check("a machine with nothing on it opens on the first-run walk", async () => {
  await page.waitForFunction(() => typeof FR !== "undefined" && FR.opened, null, { timeout: 15000 });
  await mustSee("#place-setup.on .frstep.now", "the first-run walk's open step");
});

// **The sandbox's own check is on the walk, and it reads as answering because it does.** It is the
// one thing a new person cannot fix from inside the cockpit, so a false negative sends them
// installing something they already have. Asked of health first, because `unknown` there would
// mean sbx did not answer and this check would be about nothing.
//
// Fails on: `frChecks` reading anything but `sbx.level === "satisfied"` as answering.
await check("the walk says the sandbox answers, because it does", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  if (h.sbx?.level !== "satisfied") throw new Error(`health says sbx is unusable on a machine where it answers: ${JSON.stringify(h.sbx)}`);
  const said = ((await (await mustSee("#setup .frside", "the walk's checks")).textContent()) || "");
  if (!said.includes("✓ The sandbox answers")) throw new Error(`the walk's checks do not say the sandbox answers: ${said.slice(0, 300)}`);
});

// **The warden is on the walk as information, never as a step** (SKEIN-1184,
// docs/decisions/warden-audits-and-observes.md). Without one skein shows the person the command, so a fleet
// without one is ready.
//
// Fails on: `frChecks` leaving the warden's line out, or a warden step added to
// `FIRST_RUN_STEPS`; and, for the second half, `firstRunSteps` counting the warden — the same steps
// then read differently for a warden nobody started.
await check("the walk says the warden is answering, as information rather than a step", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  if (h.warden?.level !== "satisfied")
    throw new Error(`this fixture runs a warden and health disagrees: ${JSON.stringify(h.warden)}`);
  const row = await mustSee("#setup .frcheck.frinfo", "the walk's warden line");
  const said = ((await row.textContent()) || "").toLowerCase();
  if (!said.includes("warden") || !said.includes("answering"))
    throw new Error(`the warden line does not say this fleet's warden is answering: ${said.slice(0, 300)}`);
  if (/start the warden|cargo build/.test(said))
    throw new Error(`the walk still asks for a warden, or sends somebody to a compiler: ${said.slice(0, 300)}`);
  const steps = await page.$$eval("#setup .frstep", els => els.map(e => e.dataset.step));
  if (steps.some(s => /warden/.test(s))) throw new Error(`the warden is a step: ${JSON.stringify(steps)}`);
});
await check("a fleet with no warden reads the same on the walk", async () => {
  const both = await page.evaluate(() => {
    const at = warden => JSON.stringify(firstRunSteps({
      machine: { name: "mac-studio" }, grants: { identities: [{ id: "me", credentials: [{ id: "t", kind: "fine_grained" }] }] },
      repos: [{ id: "example" }], boxes: [],
      health: { ...(FR.health || {}), logins: ["claude"], warden },
    }));
    return [at({ level: "satisfied", detail: "answering" }),
      at({ level: "unsatisfied", detail: "something is answering on that port", fix: "check it" })];
  });
  if (both[0] !== both[1]) throw new Error(`the walk reads differently with no usable warden:\n${both[0]}\n${both[1]}`);
});

// A first run has no `sandboxes.json` and no `$SKEIN_REGISTRY`. That is not a fault, and reporting
// it as one used to be the first thing anyone saw.
await check("an absent legacy registry is not reported as a fault", async () => {
  const h = await (await fetch(`http://127.0.0.1:${port}/api/health`, { headers: authHeader() })).json();
  if (h.registry?.level === "unsatisfied")
    throw new Error(`a fresh install is told its registry is broken: ${h.registry.detail}`);
});

console.log("\nadding the first repo");
// The repo comes from the rail's "+ Repo", which is on every page; the walk's own repo step opens
// the same dialog, and `next-firstrun.mjs` presses that one. Reaching it through the walk would mean
// a real agent login, which a test must not make.
const dialog = page.locator("#addrepo");
// Closed whether or not a check before this one left it open, so one failing check does not take
// every check after it down with it.
const closeDialog = async () => {
  if (await dialog.evaluate(el => el.hidden).catch(() => true)) return;
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.getElementById("addrepo").hidden, null, { timeout: 3000 }).catch(() => {});
};
const openPaste = async () => {
  await closeDialog();
  await page.locator("#addrepobtn").click();
  await mustSee("#addrepo .arcard", "the add-repo dialog");
  await dialog.locator('[data-armode="paste"]').first().click();
  await mustSee("#arpaste", "the add-repo URL field");
};

// "How do you even create a box without a repo?" — on the current cockpit, by pressing Enter in the
// branch field, whose handler launched past the disabled button. Here the first box is made by the
// same press that adds its repo, and only once the repo is added. So the property is that nothing
// is sent while there is nothing to add: Add is off, and Enter in the first box's fields sends
// neither the add nor a create.
//
// Fails on: the Add button drawn live without a target (`#argo`'s `disabled` dropped — the URL
// field's check below goes red with it, since it holds Add off for a path too), or a key handler on
// the dialog's fields that starts the add.
await check("with no repository, nothing starts a box", async () => {
  await openPaste();
  const before = sent.length;
  await page.fill("#arboxname", "my-feature");
  await page.fill("#arbranch", "my-feature");
  await page.press("#arbranch", "Enter");
  await settle(1200);
  if (!(await page.$eval("#argo", el => el.disabled))) throw new Error("Add is live with nothing to add");
  const posted = sent.slice(before).filter(s => /^POST \/api\/(repos|boxes\/)/.test(s));
  if (posted.length) throw new Error(`Enter sent ${JSON.stringify(posted)} with no repo to add`);
  if (await dialog.evaluate(el => el.hidden)) throw new Error("the dialog closed as if the add had been accepted");
});

// **The dialog must not offer what the server refuses** (SKEIN-588). `repos::add_repo` takes a
// remote — `registrable_source` (src/repos/source.rs) — and a path given as a source is refused, so
// the URL field must not invite one. Read before typing: the label and the placeholder, each
// required to be non-empty, because with a selector wrong every string is "" and a check that only
// forbade words would pass loudest on a dialog that never rendered. "On this machine only" is not
// that offer: it is a repo skein makes and keeps here (SKEIN-1660), which the server takes.
//
// Fails on: the URL field's label or placeholder offering a path; and `addRepoPasted` taking a path,
// which turns Add on for a source the add will refuse.
await check("the URL field offers a git URL and only a git URL", async () => {
  await openPaste();
  const copy = await page.evaluate(() => ({
    label: (document.getElementById("arpaste")?.closest("label")?.textContent) || "",
    placeholder: (document.getElementById("arpaste") || {}).placeholder || "",
  }));
  for (const [where, text] of Object.entries(copy)) {
    if (!text.trim()) throw new Error(`the URL field's ${where} is empty — this check read nothing`);
    const offered = text.match(/local path|path on this machine|adopts?\b|~\/code|\/home\/you/i);
    if (offered) throw new Error(`the URL field's ${where} still offers a path ("${offered[0]}"): "${text.trim()}"`);
  }
  if (!/url/i.test(copy.label)) throw new Error(`the field never names what it takes: "${copy.label.trim()}"`);
  await page.fill("#arpaste", path.join(fx.root, "my-project"));
  await settle(300);
  const said = ((await page.textContent("#arpasteprob").catch(() => "")) || "").trim();
  if (!/git URL/.test(said)) throw new Error(`a pasted path is not refused as a path: "${said}"`);
  if (!(await page.$eval("#argo", el => el.disabled))) throw new Error("Add is live for a path the add will refuse");
});

// **A green "found: folder" is the same offer in a different grammar** (SKEIN-806), so the URL
// field is not wired to a path probe, and `/api/path` itself is gone (SKEIN-947): if the route came
// back, a probe could be wired here again. The field's only answer to a path is the refusal above.
await check("there is no path probe for the field to ask", async () => {
  const probe = await fetch(`http://127.0.0.1:${port}/api/path?p=${encodeURIComponent(path.join(fx.root, "home"))}`,
    { headers: authHeader() });
  if (probe.status !== 404)
    throw new Error(`/api/path answers again (HTTP ${probe.status}), so a path probe could be wired to the URL field`);
  if (sent.some(s => s.endsWith("/api/path"))) throw new Error("the dialog asked /api/path about what was typed");
});

// **The dialog offers no shared-data folder** (SKEIN-535): the route refuses `store`, and
// `skein add --store` went with the owner's product review (SKEIN-1607). Read in every way the
// dialog adds a repo, since each draws its own fields.
await check("the add-repo dialog offers no shared-data folder, and no removed command for one", async () => {
  await closeDialog();
  await page.locator("#addrepobtn").click();
  await mustSee("#addrepo .arcard", "the add-repo dialog");
  for (const mode of ["github", "create", "paste", "local"]) {
    await dialog.locator(`[data-armode="${mode}"]`).first().click();
    await settle(150);
    const text = (await dialog.textContent()) || "";
    if (!text.trim()) throw new Error(`the add-repo dialog read as empty in ${mode} — this check read nothing`);
    if (await page.$("#ar-store, #addrepo [id*=store]"))
      throw new Error(`a shared-data folder field is back in ${mode}; POST /api/repos refuses \`store\` (SKEIN-535)`);
    if (/shared[- ]data folder|--store/i.test(text))
      throw new Error(`the dialog offers a shared-data folder or \`skein add --store\` in ${mode}: "${text.trim().slice(0, 240)}"`);
  }
});

// What a new person does: paste a URL, name the first box, and press the one button, which adds the
// repo and starts its first box (`runAddRepo`). The clone is real — `add_repo` runs it inline over
// the fixture's git host before it registers anything — and so is the create, which is why the
// checks after this can read the box's own tmux.
//
// The host is on loopback, so it is not GitHub. The current cockpit asked "Add it anyway?" on a
// first press; /next says what that costs before anything is pressed and asks nothing (A1).
//
// Fails on: the note gone from the URL field; `addRepoBody` dropping `source`; or the dialog not
// closing onto the box once the create's act ends with 0.
let addSaid = "";
await check("the add-repo dialog says what a repo off GitHub costs before anything is sent", async () => {
  await openPaste();
  await page.fill("#arpaste", githost.url);
  await page.fill("#arboxname", "main");
  await settle(200);
  const note = (await dialog.textContent()) || "";
  if (!note.includes("A repo that is not on GitHub can be added: its boxes commit, and skein gives them nothing to push with."))
    throw new Error(`the dialog does not say what a repo off GitHub costs: "${note.trim().slice(0, 300)}"`);
  const early = await (await fetch(`http://127.0.0.1:${port}/api/repos`, { headers: authHeader() })).json();
  if (early.length) throw new Error("a repo was added before Add was pressed");
});

// **The fleet is already there, and the start takes it as it finds it** (SKEIN-627). The current
// cockpit's launch was once interrupted by a create-fleet dialog; here the property is the same
// absence: the press runs to a box on screen with nothing stopping it to ask.
await check("one press adds the repo and starts its first box, with nothing stopping it to ask", async () => {
  await page.locator("#argo").click();
  const t0 = Date.now();
  for (; Date.now() - t0 < 180_000; await settle(500)) {
    if (await dialog.evaluate(el => el.hidden)) break;
    const failed = await page.$$eval("#addrepo .arstep.failed", els => els.map(e => e.textContent.trim()));
    if (failed.length) {
      addSaid = await page.$eval("#addrepo .arside", e => e.textContent).catch(() => "");
      throw new Error(`the add stopped at a step: ${failed.join(" | ")}\n${addSaid.trim().slice(0, 600)}`);
    }
  }
  if (!(await dialog.evaluate(el => el.hidden)))
    throw new Error(`the add-repo dialog never closed: ${((await dialog.textContent()) || "").trim().slice(0, 400)}`);
  // The dialog closes before the cockpit has reloaded the box list and opened the box
  // (repo-add.js: closeAddRepo, then await loadBoxes, then openBox), so the box is waited for,
  // not read once at the moment the dialog hides.
  const onBox = () => page.evaluate(() => ({ place: NX.place, box: NX.box, tabs: NX.tabs.slice() }));
  let where = await onBox();
  for (const t1 = Date.now(); Date.now() - t1 < 15_000; await settle(250)) {
    where = await onBox();
    if (where.place === "box" && where.box === "my-project-main" && where.tabs.includes("my-project-main")) break;
  }
  if (where.place !== "box" || where.box !== "my-project-main" || !where.tabs.includes("my-project-main"))
    throw new Error(`the add did not end on the box it started: ${JSON.stringify(where)}`);
  const modal = await page.evaluate(() => [...document.querySelectorAll("[role=dialog]")].filter(el => el.offsetParent).map(el => el.getAttribute("aria-label")));
  if (modal.length) throw new Error(`the start stopped on a dialog: ${modal.join(", ")}`);
});

await check("the repo is registered", async () => {
  const repos = await (await fetch(`http://127.0.0.1:${port}/api/repos`, { headers: authHeader() })).json();
  if (!repos.length) throw new Error("adding a repo through the UI registered nothing");
  if (repos[0].id !== "my-project") throw new Error(`unexpected repo id ${repos[0].id}`);
});

console.log("\nthe first box");
// **Nothing about starting a box creates a fleet, by any route** (SKEIN-576, SKEIN-627).
//
// What is left to protect is the half that always mattered: **skein must never run `sbx create`
// itself.** A fallback that did would be the one taken on exactly the day something was wrong, and
// creating a fleet is a privileged, minutes-long, machine-shaped act that must not happen because
// somebody started a box.
//
// Both routes are checked, because either alone can be true for the wrong reason: no `sbx create`
// on this machine, and nothing asked of the warden either — the fixture's warden runs the fake
// `sbx`, so a create driven through it would leave `sbx.log` looking innocent.
await check("starting a box creates no fleet — not by skein, not through the warden", async () => {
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

// The box's Agent terminal on /next, as text: from xterm's buffer, not from the DOM (SKEIN-1310),
// since `.xterm-rows` is not a reliable copy of what was said.
const agentSaid = (n = 30) => page.evaluate(n => {
  const s = terms.get("my-project-main");
  if (!s) return "(no Agent terminal for my-project-main)";
  const buf = s.term.buffer.active;
  const lines = [];
  for (let i = 0; i < buf.length; i++) {
    const l = buf.getLine(i)?.translateToString(true) || "";
    if (l.trim()) lines.push(l);
  }
  return `${lines.slice(-n).join("\n")}\n(socket readyState ${s.ws.readyState})`;
}, n);

// **It waits on the start's own answer, not on twenty seconds** (SKEIN-1272). The start ends one of
// two ways, and each says so: the box is listed, or `skein start` records why it failed in
// `starts/<box>.err` (`fleet::start::remember_start_failure`), which is the only other way out. So
// this polls for either and stops at the first. The bound is SKEIN-657's 60 seconds, there only so a
// start that answers neither way fails with this sentence instead of hanging.
await check("and the box is listed", async () => {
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
  // What the box's Agent terminal itself said. The whole reason this suite exists is that the CLI
  // is not where onboarding happens, so the terminal's own text is the evidence, not a re-run by hand.
  const pane = await agentSaid();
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
  throw new Error(`the first box was never listed (${waited}).\n--- terminal ---\n${pane}\n--- recorded ---\n${why}\n--- placed ---\n${placed}\n--- listed now ---\n${JSON.stringify(now.map(b => b.name))}\n--- last sbx calls ---\n${calls}`);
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

// **The box's Agent terminal ends attached to its agent session, as a tmux client of it**
// (SKEIN-1310). /next opens it on the terminal route (`?agent=`, src/web/next/box.js `createTerm`)
// as soon as the add's create ends, and the route's attach is a `tmux attach-session` drawing on
// the pane in the page. It used to inherit the server's own `TERM`, and where the server has none
// worth the name tmux refused — "open terminal failed: terminal does not support clear" — so the
// terminal closed on a box that had started.
//
// Asked of tmux rather than read off the page: a client on the box's own socket is the attach
// having happened, and the terminal it names is the one the server handed it. The suite pins the
// server's `TERM` to `dumb` above, so an inherited one fails here on every machine and not only in CI.
await check("the box's Agent terminal attaches to its session, whatever TERM the server has", async () => {
  const rec = await placeRecord();
  const starts = path.join(fx.root, "home", "starts", "my-project-main.err");
  const said = () => agentSaid(20);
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
      throw new Error(`the Agent terminal never attached to the box it started.\n--- recorded ---\n${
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
