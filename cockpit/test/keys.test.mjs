import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { ACTIONS, NEXT_INBOX_KEYS, nextKeySheet, nextShortcutFor, platformKeys, shortcutFor, tabShortcutFor } from "../src/keys.mjs";
import { inboxKeyFor } from "../src/inbox.mjs";

const key = (k, extra = {}) => ({ key: k, ...extra });

test("a shortcut never fires while somebody is typing", () => {
  // The whole feature. A shortcut that steals a keystroke in a text field is worse than no
  // shortcut, and the agent in a live terminal needs Escape.
  for (const where of [{ inField: true }, { inTerm: true }]) {
    for (const k of ["Escape", "j", "k", "Enter", "ArrowDown", "ArrowUp"]) {
      assert.equal(shortcutFor(key(k), where), null, `${k} fired while typing`);
    }
  }
  // And with focus nowhere in particular, they do.
  assert.equal(shortcutFor(key("Escape"), {}), "deselect");
  assert.equal(shortcutFor(key("j"), {}), "next");
  assert.equal(shortcutFor(key("ArrowUp"), {}), "previous");
  assert.equal(shortcutFor(key("Enter"), {}), "open");
});

test("the two chords every browser reserves reach a field anyway", () => {
  // ⌘K and ⌘N open the palette and the new-box dialog, and somebody typing in a field is exactly
  // who wants them — no field is expected to swallow those.
  assert.equal(shortcutFor(key("k", { metaKey: true }), { inField: true }), "palette");
  assert.equal(shortcutFor(key("n", { ctrlKey: true }), { inTerm: true }), "new-box");
  assert.equal(shortcutFor(key("K", { metaKey: true }), {}), "palette", "case does not matter");
  // Without the modifier they are ordinary letters, and `k` is a movement key.
  assert.equal(shortcutFor(key("k"), {}), "previous");
  assert.equal(shortcutFor(key("n"), {}), null);
});

test("a dialog owns its own keys", () => {
  // A key that leaks to the fleet keymap from an open dialog moves the selection behind it.
  assert.equal(shortcutFor(key("j"), { dialogOpen: true }), null);
  assert.equal(shortcutFor(key("Escape"), { dialogOpen: true }), "close-dialog");
  // And the reserved chords still work, because they are checked first.
  assert.equal(shortcutFor(key("k", { metaKey: true }), { dialogOpen: true }), "palette");
});

test("an unrecognised key is no shortcut rather than a harmless one", () => {
  assert.equal(shortcutFor(key("q"), {}), null);
  assert.equal(shortcutFor(key(""), {}), null);
  assert.equal(shortcutFor(null, {}), null);
  assert.equal(shortcutFor(key("j"), null), "next", "no focus information is not a text field");
  // A modifier chord that is not one of the two reserved ones belongs to the browser or the
  // terminal — `⌘D` must not be read as the fleet's `d`.
  assert.equal(shortcutFor(key("d", { metaKey: true }), {}), null);
  assert.equal(shortcutFor(key("l", { ctrlKey: true }), {}), null, "^L is the terminal's");
});

test("every key the board dispatches is named here", () => {
  // One table, because a keymap written as a `switch` in the page and a guard beside it is two
  // places a key can be handled and one place it can be forgotten.
  const named = new Map([
    ["Escape", "deselect"], ["j", "next"], ["ArrowDown", "next"],
    ["k", "previous"], ["ArrowUp", "previous"], ["Enter", "open"], ["o", "open"],
    ["d", "diff"], ["?", "keys"], ["/", "filter"], ["]", "next-needs-you"],
    ["L", "load"], ["l", "load"], ["[", "previous-session"], ["}", "next-session"],
  ]);
  for (const [k, action] of named) {
    assert.equal(shortcutFor(key(k), {}), action, `${k}`);
    assert.equal(shortcutFor(key(k), { inField: true }), null, `${k} fired while typing`);
  }
  for (const action of named.values()) {
    assert.ok(ACTIONS.includes(action), `${action} is not in ACTIONS`);
  }
});

// ---- the review pane's table (SKEIN-151/159, and the comment on `REVIEW` in src/keys.mjs) -------

const REV = { pane: "review" };

test("with the review pane the surface, review keys mean review actions", () => {
  const named = new Map([
    ["Escape", "rev-back"], ["ArrowLeft", "rev-back"],
    ["j", "rev-next"], ["ArrowDown", "rev-next"],
    ["k", "rev-previous"], ["ArrowUp", "rev-previous"],
    ["n", "rev-next-undecided"], ["N", "rev-previous-undecided"],
    ["ArrowRight", "rev-into"],
    ["Enter", "rev-open"], ["o", "rev-open"],
    ["e", "rev-aside"], ["u", "rev-undo"], ["/", "rev-search"],
    ["g", "rev-chord"], ["G", "rev-last"],
    ["c", "rev-comment"], ["a", "rev-approve"], ["r", "rev-request"],
    ["]", "rev-next-file"], ["[", "rev-previous-file"],
  ]);
  for (const [k, action] of named) {
    assert.equal(shortcutFor(key(k), REV), action, k);
    assert.ok(ACTIONS.includes(action), `${action} is not in ACTIONS`);
  }
});

test("no keypress in the review pane reaches the fleet map behind it", () => {
  // SKEIN-151's done-when. With boxes present the fleet's j moved a selection BEHIND the pane and
  // ↵ navigated out of review entirely — so with pane === "review", no key may resolve to a fleet
  // action. `keys` (the ? sheet) is the one deliberate exception: one sheet, whichever pane asks.
  const fleet = ["deselect", "next", "previous", "open", "diff", "filter",
                 "next-needs-you", "load", "previous-session", "next-session"];
  for (const k of ["Escape", "j", "ArrowDown", "k", "ArrowUp", "Enter", "o", "d", "?", "/",
                   "]", "L", "l", "[", "}", "m", "q", "x"]) {
    const got = shortcutFor(key(k), REV);
    assert.ok(!fleet.includes(got), `${k} leaked to the fleet as ${got}`);
  }
  // The keys the fleet binds and review does not are shadowed to nothing, not passed through.
  assert.equal(shortcutFor(key("d"), REV), null);
  assert.equal(shortcutFor(key("l"), REV), null);
  assert.equal(shortcutFor(key("}"), REV), null);
});

test("the pass-throughs the pane promises still work", () => {
  // ⌘K / ⌘N are decided before any table; ? names the fleet's own key-sheet action.
  assert.equal(shortcutFor(key("k", { metaKey: true }), REV), "palette");
  assert.equal(shortcutFor(key("n", { ctrlKey: true }), REV), "new-box");
  assert.equal(shortcutFor(key("?"), REV), "keys");
});

test("the typing guard holds in the review pane too", () => {
  for (const k of ["j", "Enter", "e", "a", "u", "/"]) {
    assert.equal(shortcutFor(key(k), { ...REV, inField: true }), null, `${k} fired while typing`);
  }
});

test("a g chord consumes the next key whole", () => {
  const pending = { ...REV, pending: "g" };
  for (let n = 1; n <= 9; n++) {
    assert.equal(shortcutFor(key(String(n)), pending), `rev-repo-${n}`);
  }
  assert.equal(shortcutFor(key("g"), pending), "rev-first");
  assert.equal(shortcutFor(key("r"), pending), "rev-repo-menu");
  assert.equal(shortcutFor(key("h"), pending), "rev-github");
  // An unknown second key ends the chord as nothing — never as a shortcut, and never as the
  // fleet's meaning of that key.
  assert.equal(shortcutFor(key("j"), pending), null);
  assert.equal(shortcutFor(key("q"), pending), null);
  // The chord belongs to the review pane; elsewhere g is not a shortcut at all.
  assert.equal(shortcutFor(key("g"), {}), null);
});

test("merge is unbound, deliberately", () => {
  // The one act that cannot be undone from this pane; one letter must not land a commit on a
  // base branch (the deliberate entries the comment on `REVIEW` in src/keys.mjs lists). Chip only.
  assert.equal(shortcutFor(key("m"), REV), null);
  assert.equal(shortcutFor(key("m"), { ...REV, pending: "g" }), null);
  assert.ok(!ACTIONS.some(a => /merge/.test(a)), "an action named merge exists — the absence was filled");
});

test("a modifier prints as the keyboard in front of you has it", () => {
  assert.equal(platformKeys("⌘K", true), "⌘K");
  assert.equal(platformKeys("⌘K", false), "Ctrl+K");
  assert.equal(platformKeys("⌥⇧]", false), "Alt+Shift+]");
  // Every occurrence, not the first: a footer names ⌘ more than once.
  assert.equal(platformKeys("⌘↵ posts · ⌘K palette", false), "Ctrl+↵ posts · Ctrl+K palette");
});


// ⌘F / Ctrl+F opens the open box's transcript search (SKEIN-1323), from anywhere a box is open —
// a field and its terminal included — and is the browser's own find otherwise. Fails on: the
// chord placed after the typing guard (null from a terminal), the box test dropped (it takes the
// browser's find with nothing open), or the popup test dropped (it acts behind a popup).
test("⌘F and Ctrl+F search the open box's transcript, and only with a box open and no popup", () => {
  for (const mod of [{ metaKey: true }, { ctrlKey: true }]) {
    assert.equal(shortcutFor(key("f", mod), { boxOpen: true }), "tx-search");
    assert.equal(shortcutFor(key("F", { ...mod }), { boxOpen: true, inTerm: true }), "tx-search");
    assert.equal(shortcutFor(key("f", mod), { boxOpen: true, inField: true }), "tx-search");
    assert.equal(shortcutFor(key("f", mod), {}), null, "no box open: the browser's find");
    assert.equal(shortcutFor(key("f", mod), { boxOpen: true, dialogOpen: true }), null);
    assert.equal(shortcutFor(key("f", { ...mod, shiftKey: true }), { boxOpen: true }), null);
  }
  assert.equal(shortcutFor(key("f"), { boxOpen: true }), null, "a bare f is a letter");
});

// ---- the page's key sheet (SKEIN-1727) ----

// What the page's dispatcher acts on: `Object.keys(NX_KEY_ACTS)`, the same list the page hands
// `nextKeySheet` (src/web/next/keys.js). The table is evaluated, not read as text: its entries are
// functions that are only called on a key, so the object builds here with nothing else of the page.
const nextActs = () => {
  const boot = readFileSync(new URL("../../src/web/next/boot.js", import.meta.url), "utf8");
  const m = /^const NX_KEY_ACTS = \{$[\s\S]*?^\};$/m.exec(boot);
  assert.ok(m, "boot.js has no NX_KEY_ACTS table");
  const acts = new Function(`${m[0]}\nreturn Object.keys(NX_KEY_ACTS);`)();
  assert.ok(acts.length >= 10, `NX_KEY_ACTS has only ${acts.length} actions`);
  return acts;
};
const sheetKeys = sheet => sheet.flatMap(s => s.items.flatMap(([keys]) => keys));

// Fails on: a row listed whatever `acts` says (the board's j/k, `d`, the review queue, or ⌥⇧[ which
// the page does not bind), or a row for an action the page does act on left out.
test("the page's sheet lists a key exactly when the page acts on it", () => {
  const acts = nextActs();
  for (const a of ["palette", "new-box", "filter", "keys", "close-dialog", "tab-1", "tab-next", "tab-previous"]) {
    assert.ok(acts.includes(a), `boot.js does not act on ${a}`);
  }
  const listed = sheetKeys(nextKeySheet(true, acts));
  for (const k of ["⌘K", "⌘N", "n", "/", "?", "esc", "⌥1", "⌥[", "⌥]"]) assert.ok(listed.includes(k), `${k} is not listed`);
  // Bound by the tables, and not acted on by the page.
  for (const k of ["⌥⇧[", "⌥⇧]", "d", "l", "L", "o", "]", "}", "g"]) assert.ok(!listed.includes(k), `${k} is listed and the page ignores it`);
  if (!acts.includes("tx-search")) assert.ok(!listed.includes("⌘F"), "⌘F is listed and the page does not act on it");
  // And an action the page drops goes from the sheet with it.
  const without = sheetKeys(nextKeySheet(true, acts.filter(a => a !== "new-box" && a !== "tab-1")));
  assert.ok(!without.includes("⌘N"), "⌘N stays listed when the page no longer acts on it");
  assert.ok(!without.includes("n"), "n stays listed when the page no longer acts on it");
  assert.ok(!without.includes("⌥1"), "⌥1…⌥9 stays listed when the page no longer acts on it");
  // Every key the sheet says opens or does something global is one `shortcutFor` returns that action for.
  for (const [k, ev] of [["⌘N", { key: "n", metaKey: true }], ["n", { key: "n" }], ["⌘K", { key: "k", metaKey: true }], ["/", { key: "/" }], ["?", { key: "?" }]]) {
    assert.ok(acts.includes(nextShortcutFor(ev, {})), `${k} does not reach an action the page acts on`);
  }
});

// SKEIN-1759. ⌘N reaches a page only in an installed-app window or full screen, so the page gives new
// box a plain `n` too. Fails on: `n` not bound, `n` taken from a terminal, a field or an open
// palette (the typing guard), `n` with a modifier taken (⌥N is a character on a Mac, ⌃N is the
// terminal's), or `shortcutFor` answering `n` (its sheet would then list a
// key its page ignores).
test("the page's n is new box, and only when nobody is typing", () => {
  assert.equal(nextShortcutFor(key("n"), {}), "new-box");
  assert.equal(nextShortcutFor(key("n"), { boxOpen: true }), "new-box");
  assert.equal(nextShortcutFor(key("n"), { inTerm: true }), null);
  assert.equal(nextShortcutFor(key("n"), { inField: true }), null);
  assert.equal(nextShortcutFor(key("n"), { dialogOpen: true }), null);
  for (const mod of ["altKey", "ctrlKey", "metaKey"]) {
    const want = mod === "altKey" ? null : "new-box";   // ⌘N / Ctrl+N are the chord, decided before the guard
    assert.equal(nextShortcutFor(key("n", { [mod]: true }), {}), want, `n with ${mod}`);
  }
  assert.equal(nextShortcutFor(key("N", { shiftKey: true }), {}), null);
  assert.equal(shortcutFor(key("n"), {}), null);
  // Everything else is still shortcutFor's answer.
  assert.equal(nextShortcutFor(key("k", { metaKey: true }), { inTerm: true }), "palette");
  assert.equal(nextShortcutFor(key("/"), {}), "filter");
  assert.equal(nextShortcutFor(key("/"), { inTerm: true }), null);
  assert.ok(ACTIONS.includes("new-box"));
  // The sheet says where the chord works, since in an ordinary tab it does not.
  const chord = nextKeySheet(true, ["new-box"])[0].items.find(([k]) => k.includes("⌘N"));
  assert.match(chord[1], /installed app or full screen/);
});

// The Inbox's rows are written in keys.mjs because it cannot import inbox.mjs. Fails on: a row
// naming a key `inboxKeyFor` ignores, or `inboxKeyFor` binding a key (here `r`, or the digits) the
// sheet leaves out.
test("the page's Inbox rows are the keys inboxKeyFor answers", () => {
  const printed = { "↓": "ArrowDown", "↑": "ArrowUp", "↵": "Enter", esc: "Escape" };
  const listed = NEXT_INBOX_KEYS.flatMap(([keys]) => keys).filter(k => k !== "…");
  for (const k of listed) {
    const ctx = k === "esc" ? { inField: true } : {};
    assert.ok(inboxKeyFor({ key: printed[k] || k }, ctx), `${k} is listed for the Inbox and inboxKeyFor ignores it`);
  }
  const probe = ["j", "k", "r", "Enter", "ArrowDown", "ArrowUp", "Escape", ..."123456789", ..."abcdefghilmnopqstuvwxyz", "?", "/"];
  const back = Object.fromEntries(Object.entries(printed).map(([a, b]) => [b, a]));
  for (const key of probe) {
    if (!inboxKeyFor({ key }, { inField: key === "Escape" })) continue;
    const shown = back[key] || key;
    const digit = /^[1-9]$/.test(key);
    assert.ok(digit ? listed.includes("1") && listed.includes("9") : listed.includes(shown), `inboxKeyFor binds ${shown} and the sheet does not list it`);
  }
  assert.ok(nextKeySheet(true, []).some(s => s.sec === "Inbox"), "the Inbox section is missing");
});

// Fails on: the paste row printed as ⌘V off a Mac, or any row dropped from the terminal section.
test("the page's terminal rows name each keyboard's own chord", () => {
  const rows = mac => nextKeySheet(mac, []).find(s => s.sec === "In a box's terminal").items.map(([k]) => k.map(x => platformKeys(x, mac)).join(" "));
  assert.deepEqual(rows(true), ["⇧↵", "⌃C", "⌘V file"]);
  assert.deepEqual(rows(false), ["Shift+↵", "Ctrl+C", "Ctrl+Shift+V file"]);
});
