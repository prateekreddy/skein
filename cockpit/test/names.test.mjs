// The build refuses a page whose scripts declare one top-level name twice (SKEIN-1757).
//
// A page is the bundle plus every part its shell includes, all classic scripts in one global scope.
// A first-run lane's `function loadMachine` replaced boot.js's gauge loader of the same name, and
// nothing failed: two `function`s raise nothing, and every node suite imports one module at a time.
// `clashes` in cockpit/names.mjs is the check, and `node cockpit/build.mjs` runs it on both pages.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { topLevelNames, clashes } from "../names.mjs";
import { pageScripts } from "../build.mjs";

const web = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "src", "web");
const names = text => topLevelNames(text).map(s => `${s.kind} ${s.name}`);

// Fails on: a scan that reads a function body, a string, a comment, a template or a regex as top
// level, or one that misses a shape a part declares a global in.
test("the scan sees each top-level binding and nothing inside a body, string, comment or template", () => {
  const text = [
    // The `;` in each comment (and the `/`, which would otherwise end a regex begun at `/*`) is what
    // would put the declaration after it in statement position for a scan that read it as code.
    "// x; function inComment() {}",
    "/* x / y; const inBlock = 1; */",
    "function outer(a) {",
    "  function inner() {}",
    "  const local = 1;",
    "  shadow = 2;",
    "}",
    "async function later() {}",
    "function* gen() {}",
    "class Widget extends Base {}",
    "const s = 'function inString() {}', t = `x ${ `function inTemplate() {}` } ${ { k: 1 }.k }`;",
    "const re = /function inRegex\\(\\) {}/g;",
    "let { a, b: renamed, c = { d: 1 }, ...rest } = obj, [e, [f]] = arr;",
    "var v",
    "const multi = {",
    "  key: function notTopLevel() {},",
    "}",
    "wrapped = function (x) { return x; };",
    "window.onWindow = () => {};",
    "x.y = 1;",
    "if (cond) { inIf = 1; }",
    "const ratio = total / count / 2;",
    "function afterDivide() {}",
  ].join("\n");
  assert.deepEqual(names(text), [
    "function outer", "function later", "function gen", "class Widget",
    "const s", "const t", "const re",
    "let a", "let renamed", "let c", "let rest", "let e", "let f",
    "var v", "const multi",
    "assign wrapped", "assign onWindow",
    "const ratio", "function afterDivide",
  ]);
});

// Fails on: a statement ended by a line break (no semicolon) swallowing the next declaration.
test("a declaration without a semicolon does not hide the one on the next line", () => {
  assert.deepEqual(names("const a = f()\nfunction g() {}\nlet b = a\n  .map(x => x)\nconst c = 1"), [
    "const a", "function g", "let b", "const c",
  ]);
});

// Fails on: the loadMachine bug building — two `function`s, two parts, no error.
test("a function declared in two parts is refused, naming both files and lines", () => {
  const problems = clashes([
    { file: "src/web/next/boot.js", text: "const x = 1;\nfunction loadMachine() { return 'gauge'; }\n" },
    { file: "src/web/next/firstrun.js", text: "\n\nfunction loadMachine() { return 'name'; }\n" },
  ], []);
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /`loadMachine`/);
  assert.match(problems[0], /src\/web\/next\/boot\.js:2/);
  assert.match(problems[0], /src\/web\/next\/firstrun\.js:3/);
  assert.match(problems[0], /silently replaces/);
});

// Fails on: a bundle module and a page part sharing a name going unseen, and a `const` clash being
// reported as the silent kind (it is the blank-page kind, and no list may excuse it).
test("a part declaring what a bundled module exports is refused, and a const clash is never allowed", () => {
  const parts = [
    { file: "cockpit/src/naming.mjs", text: "export function slug(s) { return s; }\n" },
    { file: "src/web/app/board.js", text: "const slug = 1;\n" },
  ];
  const problems = clashes(parts, [["src/web/app/board.js", "slug", "on purpose"]]);
  assert.equal(problems.length, 2, problems.join("\n"));
  assert.match(problems[0], /cockpit\/src\/naming\.mjs:1.*src\/web\/app\/board\.js:1/);
  assert.match(problems[0], /already been declared/);
  assert.match(problems[1], /no longer replaces/, "and the entry that excused nothing is stale");
});

// Fails on: a wrap passing unlisted, a listed wrap being refused, or a stale entry being kept.
test("a wrap of another part's function passes only when OVERRIDES lists it, and a stale entry fails", () => {
  // The wrap comes first, as fleetset.js does before identities.js: the parts are one script, so the
  // later `function` is hoisted above the wrap and the wrap replaces it all the same.
  const wrap = { file: "src/web/next/fleetset.js", text: "const base = showSetting;\nshowSetting = function (w) { base(w); };\n" };
  const base = { file: "src/web/next/identities.js", text: "function showSetting(which) {}\n" };
  const unlisted = clashes([wrap, base], []);
  assert.equal(unlisted.length, 1, unlisted.join("\n"));
  assert.match(unlisted[0], /`showSetting` is replaced at src\/web\/next\/fleetset\.js:2/);
  assert.match(unlisted[0], /OVERRIDES/);

  const entry = ["src/web/next/fleetset.js", "showSetting", "adds a page"];
  assert.deepEqual(clashes([wrap, base], [entry]), []);
  assert.deepEqual(clashes([base, wrap], [entry]), [], "and in the other order");

  // The wrap removed, the entry left behind.
  const stale = clashes([{ file: wrap.file, text: "const other = 1;\n" }, base], [entry]);
  assert.equal(stale.length, 1, stale.join("\n"));
  assert.match(stale[0], /Remove the entry/);

  // An assignment within the file that declared the name is that file's business.
  assert.deepEqual(clashes([{ file: "a.js", text: "let n = 0;\nn = 1;\n" }], []), []);
  // And one to another file's const throws at runtime, listed or not.
  assert.match(clashes([{ file: "a.js", text: "const k = 0;\n" }, { file: "b.js", text: "k = 1;\n" }], [])[0], /TypeError/);
});

// Fails on: the real tree having a clash the build would refuse, or `pageScripts` reading too
// little of a page for this to mean anything.
test("neither real page has a clash, and each is read in full", () => {
  for (const page of ["app", "next"]) {
    const scripts = pageScripts(join(web, page));
    assert.ok(scripts.some(s => s.file.startsWith("cockpit/src/")), `${page}: the bundle's modules are read`);
    assert.ok(scripts.some(s => s.file === `src/web/${page}/boot.js`), `${page}: its parts are read`);
    assert.deepEqual(clashes(scripts), [], `src/web/${page}`);
  }
});
