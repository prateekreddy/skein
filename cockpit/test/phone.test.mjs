import { strict as assert } from "node:assert";
import { test } from "node:test";
import { phoneBar, phoneKeyBytes, phoneOver, phoneScreen, phoneStep } from "../src/phone.mjs";

const at = (place, more = {}) => ({ place, of: "", item: "", ...more });

// What would make it fail: an item called open while the list is on screen, or one kept on another place.
test("the screen is the place, what it shows, and an Inbox item only while it is open", () => {
  assert.deepEqual(phoneScreen({ place: "inbox", box: "a", repo: "r", open: false, item: "q/1" }), at("inbox"));
  assert.deepEqual(phoneScreen({ place: "inbox", box: "a", repo: "r", open: true, item: "q/1" }), at("inbox", { item: "q/1" }));
  assert.deepEqual(phoneScreen({ place: "box", box: "a", repo: "r", open: true, item: "q/1" }), at("box", { of: "a" }));
  assert.deepEqual(phoneScreen({ place: "repo", box: "a", repo: "r" }), at("repo", { of: "r" }));
  assert.deepEqual(phoneScreen({ place: "boxes", box: "a", repo: "r" }), at("boxes"));
});

// What would make it fail: the next item after an answer pushed, so Back returns to an answered one;
// or an item put away left in the history, so one Back does nothing.
test("Back leads from an item to the list, however many were answered in between", () => {
  const one = at("inbox", { item: "q/1", over: true });
  assert.equal(phoneStep(at("inbox"), at("inbox", { item: "q/1" })), "push");
  assert.equal(phoneStep(one, at("inbox", { item: "q/2" })), "replace");
  assert.equal(phoneStep(one, at("inbox")), "back");
  assert.equal(phoneStep(one, at("box", { of: "a" })), "push");
});

// SKEIN-2097. What would make it fail: Settings' list and its pages one screen, or a page opened from
// elsewhere taken for one over the list, whose Back would lead there.
test("a page of Settings is over its list, and only when it was opened from it", () => {
  assert.deepEqual(phoneScreen({ place: "settings", setting: "cost", settingOpen: false, open: true, item: "q/1" }), at("settings"));
  const cost = at("settings", { item: "cost" });
  assert.deepEqual(phoneScreen({ place: "settings", setting: "cost", settingOpen: true }), cost);
  assert.equal(phoneStep(at("settings"), cost), "push");
  assert.equal(phoneOver(at("settings"), cost), true);
  assert.equal(phoneStep({ ...cost, over: true }, at("settings")), "back");
  assert.equal(phoneOver(at("inbox"), cost), false);
  assert.equal(phoneStep({ ...cost, over: false }, at("settings")), "replace");
});

// What would make it fail: a step back from an entry with no list under it, which leaves the page.
test("an item whose entry was not pushed over the list is not stepped back from", () => {
  assert.equal(phoneStep(at("inbox", { item: "q/1" }), at("inbox")), "replace");
});

// What would make it fail: the page's load, or a Back to a box that is gone, adding a screen.
test("the first screen, and one the page came to by itself, take the entry's place", () => {
  assert.equal(phoneStep(null, at("inbox")), "replace");
  assert.equal(phoneStep(at("box", { of: "gone" }), at("boxes"), true), "replace");
  assert.equal(phoneStep(at("boxes"), at("boxes")), "none");
});

// What would make it fail: a place with no part of the bar marked.
test("a box, a repo and Settings are under Boxes", () => {
  assert.deepEqual(["inbox", "fleet", "boxes", "box", "repo", "settings"].map(phoneBar), ["inbox", "fleet", "boxes", "boxes", "boxes", "boxes"]);
});

// What would make it fail: the arrows sent one way whatever the program asked for.
test("the arrows are spelled as the program in the terminal asked", () => {
  assert.deepEqual(["esc", "up", "down", "enter"].map(k => phoneKeyBytes(k, false)), ["\x1b", "\x1b[A", "\x1b[B", "\r"]);
  assert.deepEqual(["up", "down"].map(k => phoneKeyBytes(k, true)), ["\x1bOA", "\x1bOB"]);
  assert.equal(phoneKeyBytes("other", false), "");
});
