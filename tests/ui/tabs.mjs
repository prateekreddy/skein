// Do your open tabs survive a reload — including a reload that lands while the fleet is slow?
//
// On the current cockpit they did not, and the way they failed lost them for good rather than for
// one page load: `restoreSessions` filtered the saved tabs against the FIRST fleet snapshot, the
// server serves the last good fleet list while `sbx ls` is slow or failing, so a reload during a
// stall got an empty snapshot, dropped every tab, and the next save wrote `open: []` over the only
// record that those tabs had ever existed.
//
// /next keeps them by not asking the fleet at all: `loadView` (src/web/next/state.js) takes the
// saved tab names as they are, and the fleet only decides what each tab's dot says. That is what is
// held here, in plain node over the page's own `loadView` and `saveView` lifted out of next.html,
// since the restore is a pure function of what was saved — so it runs inside a box, where chromium
// cannot. `next.mjs` holds the same thing in a browser: a reload that keeps the tabs.
//
// # How each check is made to fail
//
// Each was planted in src/web/next/state.js, the page rebuilt, and the suite run; the check named
// went red:
//
// - `loadView` keeping only the tabs whose box is in `NX.boxes` (the current cockpit's filter):
//   "a reload before the fleet has answered keeps every tab", and with it "and a save then does not
//   erase them" and "a saved entry that is not a box name is left out", which load with no fleet.
// - `saveView` leaving `tabs` out of what it writes: "a save keeps the tabs, in strip order", and
//   the two checks that reload what it saved.
// - the `typeof t === "string"` filter dropped: "a saved entry that is not a box name is left out".
// - `loadView` taking any `place`: "a place the page does not have is not taken".
// - `saveView`'s try/catch removed: "a browser that refuses storage still gets a page".
//
//   node tests/ui/tabs.mjs
import { grab, harness, nextPage } from "./lift.mjs";

const source = ["NX", "NX_SAVED", "SETTING_PAGES", "settingPage", "saveView", "loadView"].map(n => grab(n, nextPage)).join("\n");

// The page's world, stubbed down to what the restore path touches: storage, and the fleet list the
// restore must not consult.
const scope = refuse => new Function(`
  const store = {};
  const localStorage = {
    getItem: k => { if (${refuse}) throw new Error("SecurityError"); return k in store ? store[k] : null; },
    setItem: (k, v) => { if (${refuse}) throw new Error("QuotaExceededError"); store[k] = v; },
  };
  ${source}
  return {
    NX, saveView, loadView,
    seed: v => { store[NX_SAVED] = JSON.stringify(v); },
    saved: () => JSON.parse(store[NX_SAVED] || "null"),
  };
`)();

const { check, done } = harness();

// --- the ordinary case ---------------------------------------------------------------------------
{
  const T = scope(false);
  T.NX.tabs = ["web-main", "api"];
  T.NX.place = "box";
  T.NX.box = "api";
  T.saveView();
  check("a save keeps the tabs, in strip order", T.saved().tabs, ["web-main", "api"]);
  // This reload has a fleet with both boxes in it, so only the regression below asks what an empty
  // one does.
  const R = scope(false);
  R.seed(T.saved());
  R.NX.boxes = [{ name: "web-main" }, { name: "api" }];
  R.loadView();
  check("a reload reopens what was open, in the saved order", R.NX.tabs, ["web-main", "api"]);
  check("and the box you were on", [R.NX.place, R.NX.box], ["box", "api"]);
}

// --- the regression ------------------------------------------------------------------------------
// A reload while `sbx ls` is stalling: the page has no fleet yet, and may get an empty one first.
{
  const T = scope(false);
  T.seed({ tabs: ["web-main", "api"], place: "box", box: "web-main" });
  T.NX.boxes = [];
  T.loadView();
  check("a reload before the fleet has answered keeps every tab", T.NX.tabs, ["web-main", "api"]);
  // THE bug on the current cockpit: something saves between snapshots — every `go` does — and that
  // used to write an empty list over the saved one.
  T.saveView();
  check("and a save then does not erase them", T.saved().tabs, ["web-main", "api"]);
  check("nor the box you were on", T.saved().box, "web-main");
}

// --- what is not taken from storage --------------------------------------------------------------
{
  const T = scope(false);
  T.seed({ tabs: ["web-main", 7, null, { box: "x" }], place: "review", box: "web-main" });
  T.loadView();
  check("a saved entry that is not a box name is left out", T.NX.tabs, ["web-main"]);
  check("a place the page does not have is not taken", T.NX.place, "inbox");
}

// --- nothing saved, and storage refused ----------------------------------------------------------
{
  const T = scope(false);
  T.loadView();
  check("a first visit opens nothing and starts on the Inbox", [T.NX.tabs, T.NX.place], [[], "inbox"]);
}
{
  const T = scope(true);
  let threw = "";
  try { T.loadView(); T.NX.tabs = ["web-main"]; T.saveView(); } catch (e) { threw = String(e && e.message); }
  check("a browser that refuses storage still gets a page", threw, "");
}

done();
