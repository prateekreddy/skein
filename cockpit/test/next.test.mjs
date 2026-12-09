// The new cockpit's page (`src/web/next/`, served at `/next`), as text: what nothing that imports
// `cockpit/src` is in a position to check.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readFileSync } from "node:fs";

const read = rel => readFileSync(new URL(`../../${rel}`, import.meta.url), "utf8");
const rootBlock = css => {
  const m = /^ {2}:root \{\n[\s\S]*?\n {2}\}$/m.exec(css);
  assert.ok(m, "no :root block");
  return m[0];
};

// The tokens are a copy until the swap deletes src/web/app (see the comment atop tokens.css), and a
// copy is a thing that drifts. Fails on: changing a token in one file and not the other.
test("the new cockpit's visual tokens are the current cockpit's", () => {
  assert.equal(rootBlock(read("src/web/next/tokens.css")), rootBlock(read("src/web/app/cockpit.css")));
});
