import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  ADD_REPO_FOLDER_MAX_BYTES, ADD_REPO_FOLDER_MAX_FILES, ADD_REPO_LOCAL_STARTS, addRepoBody, addRepoFolderFiles, addRepoFolderProblem, addRepoFolderSays, addRepoIdOf, addRepoIdProblem, addRepoIdentities,
  addRepoBoxNameProblem, addRepoLocalBody, addRepoLocalNameProblem, addRepoLocalTarget, addRepoNameProblem, addRepoPasted,
  addRepoPastedPush, addRepoPushed, addRepoRows, addRepoSlugOf, addRepoSteps, addRepoSummary,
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
  assert.deepEqual(addRepoBody({ source: "s" }, "", " tools-b "), { source: "s", id: "tools-b" });
});

// Broken by: a name another repo has let through (it is refused only after the press); the same
// repository taken for another; or a name the server refuses let through.
test("a repo's name in skein is its own or the one typed, and says when it cannot have it", () => {
  for (const [source, id] of [["https://github.com/acme/Web.git", "Web"], ["https://git.example.com/a/b/", "b"], ["git@github.com:acme/web.git", "web"], ["", ""]]) assert.equal(addRepoIdOf(source), id);
  const repos = [{ id: "tools", slug: "acme/tools" }, { id: "notes", slug: "" }];
  const b = { source: "https://github.com/beta/tools.git", slug: "beta/tools", repos };
  assert.equal(addRepoIdProblem(b), "tools is already acme/tools in skein. Give this one another name under Name in skein, such as beta-tools.");
  assert.equal(addRepoIdProblem({ ...b, name: "beta-tools" }), "");
  assert.match(addRepoIdProblem({ ...b, name: " notes " }), /^notes is already a repo in skein\. Give this one another name, such as beta-tools\.$/);
  assert.equal(addRepoIdProblem({ ...b, source: "https://github.com/Acme/tools", slug: "Acme/tools" }), "");
  for (const bad of ["../x", ".x", "a b", "visiting-x"]) assert.notEqual(addRepoIdProblem({ ...b, name: bad }), "", bad);
  assert.match(addRepoIdProblem({ source: "https://github.com/acme/.github.git", slug: "acme/.github" }), /^\.github cannot be its name in skein\. Give it another/);
  assert.equal(addRepoIdProblem(), "");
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

// What would make it fail: a pasted repo said to be one skein can push to before anything looked, with
// an identity that holds nothing to push with or a remote no identity reaches.
test("the footer never says a pasted repo can be pushed to", () => {
  const web = "https://github.com/acme/web";
  assert.equal(addRepoPastedPush(web, { canList: true }), null);
  assert.equal(addRepoPastedPush(web, { canList: false }), false);
  assert.equal(addRepoPastedPush(web, null), false);
  assert.equal(addRepoPastedPush("https://git.example.org/acme/web", { canList: true }), false);
  assert.equal(addRepoSummary({ slug: "acme/web", identity: "work", push: null }), "acme/web · as work");
});

// ---------- a repo that lives only on this machine (SKEIN-1660) ----------

// Broken by: a leading '.' or '-' let through (the server refuses the id after the folder went up);
// the folder start armed with no folder; a copy armed by a path.
test("a machine-only repo is armed by a name the server takes and by what its start needs", () => {
  assert.equal(addRepoLocalNameProblem("my-project.v2"), "");
  for (const bad of ["", " ", ".hidden", "-x", "a..b", "a/b", "with space", "x".repeat(129)]) {
    assert.notEqual(addRepoLocalNameProblem(bad), "", JSON.stringify(bad));
  }
  assert.deepEqual(addRepoLocalTarget({ name: " notes ", start: "empty" }), { name: "notes", start: "empty", from: "" });
  assert.equal(addRepoLocalTarget({ name: "notes", start: "folder", files: 0 }).problem, "Choose the folder to start it from.");
  assert.deepEqual(addRepoLocalTarget({ name: "notes", start: "folder", files: 3 }), { name: "notes", start: "folder", from: "" });
  assert.match(addRepoLocalTarget({ name: "notes", start: "copy", from: "/home/agent/code" }).problem, /path on a machine/);
  assert.deepEqual(addRepoLocalTarget({ name: "notes", start: "copy", from: " https://github.com/a/b " }),
    { name: "notes", start: "copy", from: "https://github.com/a/b" });
  assert.match(addRepoLocalTarget({ name: "", start: "empty" }).problem, /Name the repo/);
  assert.deepEqual(ADD_REPO_LOCAL_STARTS.map(x => x.key), ["empty", "folder", "copy"]);
});

// Broken by: an identity or a source sent beside `local` (the server refuses the add); the ticket
// left off a folder; `from` sent for a start that is not a copy.
test("the add of a machine-only repo sends `local` and nothing of GitHub's", () => {
  assert.deepEqual(addRepoLocalBody({ name: "notes", start: "empty", from: "" }), { local: { name: "notes", start: "empty" } });
  assert.deepEqual(addRepoLocalBody({ name: "site", start: "folder", from: "" }, "t1"), { local: { name: "site", start: "folder", upload: "t1" } });
  assert.deepEqual(addRepoLocalBody({ name: "c", start: "copy", from: "https://x.test/r.git" }, "t1"),
    { local: { name: "c", start: "copy", from: "https://x.test/r.git" } });
});

// Broken by: the picked folder's own name left on each path (every file lands one directory down);
// a .git sent (the server refuses the file and the upload stops there); sizes not summed.
test("a picked folder is sent by each file's path inside it, without what is under a .git", () => {
  const picked = addRepoFolderFiles([
    { webkitRelativePath: "site/README.md", size: 2048 },
    { webkitRelativePath: "site/src/main.rs", size: 1024 },
    { webkitRelativePath: "site/.git/config", size: 10 },
    { webkitRelativePath: "site/vendor/.GIT/HEAD", size: 10 },
    { webkitRelativePath: "site/.gitignore", size: 0 },
  ]);
  assert.equal(picked.root, "site");
  assert.deepEqual(picked.files.map(f => f.rel), ["README.md", "src/main.rs", ".gitignore"]);
  assert.equal(picked.skipped, 2);
  assert.equal(addRepoFolderSays(picked), "3 files, 3 KB from site. 2 under .git left out.");
  assert.equal(addRepoFolderSays(null), "No folder chosen yet.");
  assert.equal(addRepoFolderSays(addRepoFolderFiles([{ webkitRelativePath: "x/.git/HEAD", size: 1 }])),
    "That folder holds only a .git directory, which is not read.");
  assert.equal(addRepoFolderSays(addRepoFolderFiles([{ webkitRelativePath: "big/a.bin", size: 3 * 1024 * 1024 }])), "1 file, 3.0 MB from big");
});

// Broken by: `addRepoFolderProblem` answering "" for any folder (both refusals, and Add armed);
// the folder start's `says` as it was, promising nothing about `#!`.
test("a folder past what skein takes is refused before any of it is sent, and the dialog says what happens to executables (SKEIN-1673)", () => {
  const of = (n, size) => ({ root: "site", files: Array.from({ length: n }, (_, i) => ({ rel: `f${i}` })), bytes: size, skipped: 0 });
  assert.equal(addRepoFolderProblem(null), "");
  assert.equal(addRepoFolderProblem(of(ADD_REPO_FOLDER_MAX_FILES, ADD_REPO_FOLDER_MAX_BYTES)), "");
  const many = addRepoFolderProblem(of(ADD_REPO_FOLDER_MAX_FILES + 1, 10));
  assert.equal(many, "This folder has 20001 files, and skein takes at most 20000 files and 2048 MB for a new repo, all its files together. "
    + "Choose a folder without what need not be in the repo (build output, downloaded packages), or start the repo empty.");
  const big = addRepoFolderProblem(of(2, ADD_REPO_FOLDER_MAX_BYTES + 1));
  assert.match(big, /^This folder is 2049 MB, and skein takes at most 20000 files and 2048 MB /);
  assert.equal(addRepoLocalTarget({ name: "site", start: "folder", files: 2, tooBig: big }).problem, big);
  assert.equal(addRepoLocalTarget({ name: "site", start: "empty", files: 2, tooBig: big }).problem, undefined);
  const says = ADD_REPO_LOCAL_STARTS.find(x => x.key === "folder").says;
  assert.match(says, /A browser does not tell skein which files are executable: a file that starts with #! is made executable and no other is/);
  assert.match(says, /At most 20000 files and 2048 MB\.$/);
});

// Broken by: the GitHub steps drawn for a repo with no GitHub side; the upload step drawn for a
// start with no folder; the summary promising an identity.
test("the steps and the summary of a machine-only repo say nothing of GitHub", () => {
  const empty = addRepoSteps({ local: "empty", slug: "notes", identity: "work" });
  assert.deepEqual(empty.map(s => [s.key, s.title]), [
    ["clone", "Make it on this machine"], ["box", "Create its first box"], ["agent", "Start the agent"],
  ]);
  assert.equal(empty[0].note, "notes, kept only on this machine, with a first commit");
  const folder = addRepoSteps({ local: "folder", slug: "site", at: "upload", sent: "4 of 9 files sent" });
  assert.deepEqual(folder.map(s => [s.key, s.state]), [["upload", "doing"], ["clone", "todo"], ["box", "todo"], ["agent", "todo"]]);
  assert.equal(folder[0].note, "4 of 9 files sent");
  assert.match(addRepoSteps({ local: "copy", slug: "c" })[0].note, /copies every branch and tag once/);
  assert.equal(addRepoSteps({ slug: "a/b" })[0].title, "Check access and clone");
  assert.equal(addRepoSummary({ slug: "notes", identity: "work", local: true, box: "first" }), "notes · only on this machine · no GitHub token · box first");
});

// SKEIN-2140. What would make it fail: a rule other than `fleet::valid_short_name`'s, which refuses
// the box only once its repo has been added.
test("a first box's name is judged as the server judges it, and an empty one is skein's to choose", () => {
  for (const good of ["", "  ", "a", "swift-otter", "v2", "x".repeat(40)]) assert.equal(addRepoBoxNameProblem(good), "", JSON.stringify(good));
  for (const bad of ["Bad", "a b", "a_b", "-a", "a-", "x".repeat(41)]) assert.notEqual(addRepoBoxNameProblem(bad), "", JSON.stringify(bad));
});
