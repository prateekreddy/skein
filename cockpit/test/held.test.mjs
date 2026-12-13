import { strict as assert } from "node:assert";
import { test } from "node:test";
import { heldNote } from "../src/held.mjs";

test("nothing held, nothing said", () => {
  // Fails if a note is drawn for a field the server did not say is held — the always-there note
  // this replaced, which said "$SKEIN_AI overrides this" whether or not it was set.
  assert.equal(heldNote("box_plugin", {}), "");
  assert.equal(heldNote("box_plugin", undefined), "");
  assert.equal(heldNote("box_plugin", { other: "SKEIN_OTHER" }), "");
});

test("a held switch is held off, by the variable the server names", () => {
  // Fails if the variable's name is not the server's, or if a switch is said to be merely "held"
  // when the only way the environment can hold one is off.
  assert.equal(heldNote("box_plugin", { box_plugin: "SKEIN_BOX_PLUGIN" }), "held off by <code>$SKEIN_BOX_PLUGIN</code>");
});
