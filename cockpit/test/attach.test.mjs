import { strict as assert } from "node:assert";
import { test } from "node:test";
import { attachHandover, attachWaitWord } from "../src/attach.mjs";

// SKEIN-269, on the owner's own numbers: 511s of waiting, and which end held it is a different
// answer depending only on what the server says it spent.
test("the two clocks name which end of the wire held a slow upload, and a quick one says nothing", () => {
  assert.equal(attachWaitWord(511087, 1600, 4000), " — 511.1s, of which the box took 1.6s: the rest went before the request left this browser");
  assert.equal(attachWaitWord(511087, 509000, 4000), " — 511.1s, and 509.0s of it was the box");
  assert.equal(attachWaitWord(511087, -1, 4000), " — 511.1s, and this skein does not say where it went");
  assert.equal(attachWaitWord(120, 90, 4000), "");
  assert.equal(attachWaitWord(3999, 0, 4000), "");
});

test("a dropped folder is handed over as its directory, loose files one by one, as a bracketed paste", () => {
  const one = attachHandover(["/tmp/skein-drop-a/shot.png"]);
  assert.equal(one.text, "/tmp/skein-drop-a/shot.png");
  assert.equal(one.paste, "\x1b[200~/tmp/skein-drop-a/shot.png\x1b[201~ ");
  const folder = attachHandover([
    "/tmp/skein-drop-b/samples/1.csv", "/tmp/skein-drop-b/samples/deep/2.csv", "/tmp/skein-drop-b/notes.md",
  ]);
  assert.equal(folder.text, "/tmp/skein-drop-b/samples /tmp/skein-drop-b/notes.md");
  // The space is after the closing marker, never inside the paste, and nothing presses Enter.
  assert.ok(folder.paste.endsWith("\x1b[201~ "));
  assert.ok(!/[\r\n]/.test(folder.paste));
  assert.deepEqual(attachHandover([]), { text: "", paste: "" });
});
