import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  addRepoBody, addRepoIdentities, addRepoNameProblem, addRepoPasted, addRepoPushed, addRepoRows,
  addRepoSlugOf, addRepoSteps, addRepoSummary,
} from "../src/addrepo.mjs";

const NOW = Date.parse("2026-12-10T12:00:00Z");

// Broken by: the App counted as a token (an App-only identity offered Create); a read token counted.
test("the identity menu says what each holds, and only one with a token may make a repository", () => {
  const ids = addRepoIdentities({ identities: [
    { id: "work", name: "Work", login: "wk", credentials: [{ id: "app", kind: "app" }, { id: "t", kind: "fine_grained" }] },
    { id: "bot", name: "", credentials: [{ id: "app", kind: "app" }, { id: "read", kind: "fine_grained", reads_only: true }] },
    { id: "none", credentials: [] },
  ] });
  assert.deepEqual(ids.map(i => [i.label, i.holds, i.canCreate, i.canList]), [
    ["Work", "the GitHub App and 1 token", true, true],
    ["bot", "the GitHub App", false, true],
    ["none", "nothing that can push", false, false],
  ]);
  assert.deepEqual(addRepoIdentities(null), []);
});

test("a push time reads as how long ago", () => {
  assert.equal(addRepoPushed("2026-12-10T11:54:00Z", NOW), "pushed 6 min ago");
  assert.equal(addRepoPushed("2026-12-10T10:00:00Z", NOW), "pushed 2 h ago");
  assert.equal(addRepoPushed("2026-12-09T12:00:00Z", NOW), "pushed yesterday");
  assert.equal(addRepoPushed("2026-11-26T12:00:00Z", NOW), "pushed 2 w ago");
  assert.equal(addRepoPushed("", NOW), "");
});

// Broken by: the already-added check made case-sensitive (GitHub slugs are not); the search
// ignored; already-added repos left in place rather than last; read-only drawn as Can push.
test("the list filters by what was typed, marks what skein has and puts it last, and says read only", () => {
  const listing = { repos: [
    { slug: "Acme/Synapse", push: true, pushed_at: "2026-12-10T11:54:00Z", credential: "t" },
    { slug: "acme/web", push: true, visibility: "private", credential: "app", clone_url: "https://github.com/acme/web.git" },
    { slug: "acme/infra", push: false, credential: "t" },
  ] };
  const rows = addRepoRows(listing, ["acme/synapse"], "", NOW);
  assert.deepEqual(rows.map(r => [r.slug, r.access, r.pickable]), [
    ["acme/web", "Can push", true], ["acme/infra", "Read only", true], ["Acme/Synapse", "Already added", false],
  ]);
  assert.equal(rows[2].clone_url, "https://github.com/Acme/Synapse.git");
  assert.deepEqual(addRepoRows(listing, [], "INF", NOW).map(r => r.slug), ["acme/infra"]);
});

// Broken by: the path check removed (a path is sent and refused only after the request).
test("a pasted path is refused before anything is asked, and a git URL is accepted", () => {
  assert.match(addRepoPasted("/Users/me/code/x").problem, /path on a machine/);
  assert.match(addRepoPasted("~/x").problem, /path/);
  assert.match(addRepoPasted("").problem, /Paste/);
  assert.match(addRepoPasted("acme/web").problem, /does not look like a git URL/);
  assert.deepEqual(addRepoPasted(" git@github.com:acme/web.git "), { source: "git@github.com:acme/web.git", problem: "" });
  assert.equal(addRepoPasted("https://gitlab.com/a/b").problem, "");
  assert.equal(addRepoSlugOf("git@github.com:Acme/Web.git"), "acme/web");
  assert.equal(addRepoSlugOf("https://github.com/acme/web"), "acme/web");
  assert.equal(addRepoSlugOf("https://gitlab.com/acme/web"), "");
});

test("a new repository's name is one GitHub takes", () => {
  assert.equal(addRepoNameProblem("good-name_1.x"), "");
  assert.match(addRepoNameProblem("bad name"), /letters, digits/);
  assert.match(addRepoNameProblem(".."), /letters/);
  assert.match(addRepoNameProblem(""), /Name the/);
});

// Broken by: the App's id sent as a credential (the host has no stored token "app" and refuses);
// a stored token's id not sent (the add would ask GitHub to choose again); the identity left out.
test("the add reuses the token that reached the repo by id, sends none for the App, and names the identity", () => {
  assert.deepEqual(addRepoBody({ source: "s", credential: "t1" }, "work"), { source: "s", identity: "work", credential: "t1" });
  assert.deepEqual(addRepoBody({ source: "s", credential: "app" }, "work"), { source: "s", identity: "work" });
  assert.deepEqual(addRepoBody({ source: "s" }, ""), { source: "s" });
});

// Broken by: the failing step's reason not replacing its note; a finished step not drawn done; the
// create step shown for a repo that already exists.
test("the steps say which is under way, which are done, and where it stopped and why", () => {
  const plain = addRepoSteps({ slug: "acme/web", identity: "work", box: "web-1", branch: "main" });
  assert.deepEqual(plain.map(s => s.key), ["clone", "box", "agent"]);
  assert.ok(plain.every(s => s.state === "todo"));
  assert.equal(plain[1].title, "Create the box web-1");
  assert.match(plain[1].note, /branch main/);
  const made = addRepoSteps({ create: true, slug: "acme/new", at: "box", done: ["create", "clone"], failed: "the name is taken" });
  assert.deepEqual(made.map(s => s.state), ["done", "done", "failed", "todo"]);
  assert.equal(made[2].note, "the name is taken");
  assert.equal(addRepoSteps({ at: "clone" })[0].state, "doing");
});

test("the footer says what Add will do", () => {
  assert.equal(addRepoSummary({ slug: "acme/web", identity: "work", push: true, box: "web-1", branch: "main" }),
    "acme/web · as work · can push · box web-1 from main");
  assert.equal(addRepoSummary({ slug: "acme/infra", push: false }), "acme/infra · read only");
  assert.equal(addRepoSummary({}), "");
});
