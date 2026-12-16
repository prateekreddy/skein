// The cockpit's page, `src/web/next.html`, as it runs: its `esc`, and its inline script compiling.
//
// The suites beside this one import `cockpit/src`, which is not the page: a page whose script does
// not parse, or whose `esc` lost a character, leaves every one of them green. So these take the
// page's own code out of the built page and run it. The rules about what the page's text may hold
// (a quoted interpolation in a handler, a call to an undeclared function, an unjudged
// `window.open`) are lines nobody has written yet, and `tools/page-check.py` holds them.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const PAGE = readFileSync(new URL("../../src/web/next.html", import.meta.url), "utf8");

// Fails on: dropping any of the five characters from `esc`.
test("esc encodes everything that can end an attribute or a tag", () => {
  // To the first line that ends its statement: the page writes it over two.
  const line = PAGE.match(/^const esc = [\s\S]*?;$/m);
  assert.ok(line, "the page still defines esc");
  const esc = new Function(`${line[0]}; return esc;`)();
  assert.equal(esc(`&<>"'`), "&amp;&lt;&gt;&quot;&#39;");
  // Callers pass it anything: a number is its digits, and a missing value is nothing at all, never
  // "null".
  assert.equal(esc(5), "5");
  assert.equal(esc(null), "");
  assert.equal(esc(undefined), "");
});

// A syntax error anywhere in the inline script fails the WHOLE script before a line of it runs, and
// nothing else would see it: `tests/page_scripts.rs` reads declarations out of the text, the
// suites beside this one import modules the page does not contain, and `cargo build` never opens the
// page.
//
// Parsed, not run: `new Function` compiles the body and stops.
//
// Fails on: any unbalanced brace, quote or backtick in the page's inline script.
test("the page's inline script parses", () => {
  const blocks = [...PAGE.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/g)];
  assert.equal(blocks.length, 1, "the page is one inline script — see tests/page_scripts.rs");
  new Function(blocks[0][1]);
});
